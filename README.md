# rossii — an ACP terminal UI for Goose

**rossii** is a full terminal user interface for [Goose](https://github.com/block/goose). It speaks
the **Agent Client Protocol (ACP)** to `goose acp` and renders the conversation itself — streaming
answers, thinking, tool calls, permission prompts, tokens and cost — while keeping the workflow
around it: per-project memory, session sets, worktrees, provider/model switching and model
discovery.

It is not a wrapper that types `goose session` for you anymore. The chat *is* rossii; the classic
Goose TUI is an opt-in fallback (`ROSSII_ACP_MODE=classic`).

> **A personal project first.** rossii exists because I wanted a better chat for Goose and I use it
> every day. It is shaped by my own setup — Linux, the Goose builds I happen to run, my providers — so
> there is no support promise and no roadmap beyond what I need. Issues and PRs are welcome; an SLA
> is not.
>
> **⚠ Tested only on Linux.** May work on macOS (no `secret-tool`, file-based secrets work). Windows is not supported.
>
> Requires a Goose build with the `acp` subcommand — verified on **1.50.0**, **1.57.0** and **1.64.0**.

> **Renamed in 3.0.0.** The project was called **cgoose** up to 2.4.0 — *Anser rossii*, Ross's goose, is
> the smallest goose there is.
> Settings are read from `~/.config/rossii`, falling back to the old `~/.config/cgoose`, and the
> `ROSSII_*` environment variables still honour their `CGOOSE_*` spellings.

---

## Demo — the chat

![rossii chat](chat.gif)

Live configuration from inside the running chat — the `/config` dialog, the model list with its
context limits (here **Fetch models from API** pulled 712 models from the provider), and a prompt
answered without leaving the session.

---

## Demo — the wizard

![rossii workflow](flow.gif)

The wizard is still there — it collects the session, set, provider and model — but it now opens
straight into rossii's own chat.

---

## Screenshots

| Session list | New session |
|:--:|:--:|
| ![sessions](sessions.jpg) | ![new session](new-session.jpg) |
| Provider selection | Model selection |
| ![providers](providers.jpg) | ![models](models.jpg) |

---

## Why rossii?

Goose's CLI works, but every session raises the same questions: which provider did I use in this
project, with which model, under which name, with which system prompt and extensions? And once the
session is running, changing any of that means restarting it.

**rossii remembers** — and lets you change the answer *while the session runs*:

- per-project history of sessions, providers, models and sets;
- a chat UI built for long turns: streaming, tool calls, permissions, scrollback, watchdogs;
- live reconfiguration — switch provider, model, session set or session without losing the conversation;
- the same Goose data (`config.yaml`, `custom_providers/`, `sessions.db`), so `goose` and rossii see
  the same sessions.

---

## Installation

### Option 1: One-liner — the latest release (no runtime needed)

```bash
curl -fsSL https://raw.githubusercontent.com/viorn/rossii/main/install-release.sh | sh
```

Fetches the newest GitHub release, checks its SHA-256 and installs the binary to
`~/.local/bin/rossii`. Pin a tag or a target directory with
`sh -s -- --version v3.5.1 --dir /usr/local/bin`; `--help` shows the rest.

### Option 2: Standalone binary (no runtime needed)

```bash
bash build.sh
./rossii
```

Requires **Bun** to build; the resulting binary runs without Bun on glibc Linux x86_64 — see
[Requirements and compatibility](#requirements-and-compatibility).

### Option 3: Local install (requires Bun)

```bash
bash install.sh
rossii
```

Installs source + deps to `~/.local/lib/rossii/` and a launcher to `~/.local/bin/rossii`
(make sure `~/.local/bin` is in `PATH`).

### Option 4: Run from source (requires Bun)

```bash
bun install
bun start
```

### Updating

```bash
rossii update            # install the latest stable release
rossii update --check    # only report what is available
rossii update --pre      # take the newest published release, prereleases included
rossii update --version v3.5.2 --dir /usr/local/bin
```

It downloads the matching `rossii-<version>-linux-x86_64` asset, verifies its SHA-256
(the asset digest, falling back to the published `.sha256`), and replaces the running
binary atomically. Run from source, it installs to `~/.local/bin/rossii` instead.
`ROSSII_REPO`, `ROSSII_INSTALL_DIR` and `GITHUB_TOKEN` are honoured; `--help` lists
the rest.

---

## The chat

rossii spawns `goose acp` and drives it as an ACP client. One command resumes a session, picks the
set/provider/model from the project's history, and keeps everything changeable from inside the chat.

- **Streaming** — assistant text is rendered as it arrives under an `💬 Answer · N chars`
  label that counts the characters received so far and shows the elapsed time since the
  prompt was sent, updated with every chunk (`💬 Answer · 769 chars · 2.3s`; replayed history
  has no timing). Thinking and tool calls fold into one-line
  bars (`💭 Thought · N chars`, `✅ shell · 1.2k chars`) instead of expanding mid-turn, so a long
  turn keeps the answer in view; a left click (or `/think` / `/tool`) opens a block, and the
  command of a tool call sits under its bar. Consecutive tool calls are grouped into one
  `Tools · N` node, and the whole working part of a segment sits under one `Working` node that
  sums the thought characters and aggregates the tool statuses (see
  [Working tree](#working-tree)). `ROSSII_ACP_BLOCKS` picks another behaviour —
  `live`, `open`, `done` (see [Thinking and tool blocks](#thinking-and-tool-blocks)). A
  whitespace-only chunk (goose sends a bare `\n\n` between a tool call and the next text) never
  opens an answer, so no empty `💬 Answer · 0 chars` bars appear. The status bar tracks the current
  set, context usage, tokens and cost.
- **Turns** — a new question opens with a dim dashed rule carrying the date and time
  (`┈┈ 2026-12-18 00:43:07 ┈┈`), so a long session reads as separate exchanges instead of one wall
  of text; a replayed history (`session/load`) gets the same rules as the live conversation
  did. Every question itself is a
  left-gutter quote (`▌ …`) in bold, so the user's words stand out from the answers.
  Switching sessions (`/session`) or starting a new one clears the screen — the previous
  conversation is not carried over (a fork keeps it, since the copy starts as that conversation).
- **Its own screen** — the chat owns the alternate screen and scrolls the transcript itself
  (mouse wheel, PgUp/PgDn, Ctrl+Shift+F to search) while the composer stays pinned at the bottom.
  Streaming never yanks the view back. On exit the transcript is printed to the normal screen, so
  it stays in your scrollback. `ROSSII_CHAT_MAIN_SCREEN=1` restores the inline renderer.
- **Permissions** — `session/request_permission` requests appear as framed dialogs (queued when
  several tool calls ask at once); Esc or Ctrl+C rejects them. During a turn Esc/Ctrl+C cancels it.
- **Adding to a running turn (steering)** — Enter during a turn does **not** throw away what the
  model has already done: it adds a message to that turn (goose's `session/steer`). The transcript
  shows `⤴ steering: …` on send, `⤴ steer queued: …` once the agent acknowledges it, and a real
  `❯ …` line at the moment the model actually receives the text — on a turn boundary (after a
  finished answer or a tool result), so a long generation makes it wait. Esc still cancels the
  turn, and a steer still in the queue dies with it: the chat says so and hands the text back to
  the composer. On a goose without steering the chat warns once and sends the text as a normal
  prompt after the turn; `ROSSII_ACP_STEER=0` turns the feature off, and then Enter during a turn
  does nothing and the draft stays in the composer. While a turn runs, the empty composer shows
  the two keys as a dim placeholder (`Enter — add to this turn · Esc — cancel`) that disappears
  as soon as you type.
- **History** — resuming replays the conversation into the chat; sessions are read straight from
  `sessions.db`, so sessions created by `goose` itself are listed too.
- **Watchdogs** — a silent agent is cancelled (5 minutes), but only when it is really silent: a
  permission prompt waiting for you, an open menu or a **tool call that is still running** (its own
  30-minute threshold) is not silence, so a `sleep 600` or a long build is never cut short. One turn
  is capped at 4 hours. `/timeout 30m` changes the idle guard, `/timeout tool 1h` the tool one, and
  the value is saved for the directory (`/timeout reset` forgets it); `ROSSII_ACP_*_TIMEOUT_MS`
  overrides them for a single run and the chat says so.

### Thinking and tool blocks

Both block kinds behave the same way, and `ROSSII_ACP_BLOCKS` decides *when* they are open —
a value can be a name or its number:

| Value | While chunks arrive | Once the block is finished |
|-------|---------------------|----------------------------|
| `live` (`1`) | expanded | collapsed |
| `open` (`2`) | expanded | expanded |
| `done` (`3`) | collapsed | expanded |
| `closed` (`4`, default) | collapsed | collapsed |

`closed` is the default: a turn shows the answers and the bars, not the reasoning and the tool
output scrolling past, and the transcript stops being pushed around by a long turn. Open what you
want to read — a click on the bar, `/think` and `/tool`. `live` is the behaviour rossii had before
the setting existed (reasoning visible as it streams, folded afterwards), `open` keeps everything
expanded, and `done` stays quiet during the turn and reveals each block once it stops.

The mode only sets the *automatic* state — a click, `/think expand|collapse` and
`/tool expand|collapse` still win, and the choice sticks for that block. An unusable value warns in
the chat and keeps `closed`.

### Working tree

The working part of a turn segment is a small tree, so a long turn collapses to a single line:

```
 ▾ Working · Thoughts: 34 chars · Tools: ✅ 2 · ❌ 1 · click to collapse
  ├─ 💭 Thought · 21 chars · click to expand
  ├─ ▾ Tools · 3 · ✅ 2 · ❌ 1 · click to collapse
  │    ├─ ✅ · shell · click to expand
  │    ├─ ✅ · shell · click to expand
  │    └─ ❌ · shell · click to expand
  └─ 💭 Thought · 13 chars · click to expand
 💬 Answer · 7 chars
```

- `Working` wraps every thought burst and every `Tools · N` group of the segment in arrival
  order; its bar shows the summed thought size and the aggregated tool statuses (each part only
  when such a child exists). A visible answer, a user message or the turn end closes the segment,
  so a tool call after an answer opens a fresh `Working` node. The answer itself is never
  foldable.
- `Tools · N` groups runs of consecutive tool calls; a new thought burst starts a new group but
  stays in the same `Working` node.
- `ROSSII_ACP_BLOCKS` drives every level, and a manual toggle wins: a left click on a bar,
  `/work` for the `Working` nodes, `/tool group` for the `Tools · N` nodes, `/think` / `/tool` for
  the leaves. `/think` and `/tool` on a hidden target open the collapsed ancestors first, so a
  command never toggles something invisibly.

### Slash commands

Type `/` on the first line of the composer and the list opens by itself — the chat's commands first,
then goose's (builtins, your recipes and skills, as goose announces them). `Tab` opens or re-opens it
after `Esc`, `↑`/`↓` pick, `Enter` applies the pick **and runs it**, `Esc` closes the menu and keeps
what you typed; typing narrows it (prefix match first, then substring), and a space closes it — `/model `
has arguments, and this menu completes names. `Tab` on an open menu inserts the command without running
it.

The menu is a shortcut for typing, not a filter: type the commands out in full any time.

| Command | What it does |
|---------|--------------|
| `/config` | Menu: provider, model, set, session |
| `/provider [name]` | Switch provider (applied to the running session) |
| `/model [name\|fetch]` | Switch model, or fetch the provider's model list from its API |
| `/effort [level]` | Thinking effort (`thinking_effort`): how hard the model reasons |
| `/set [name\|default\|none]` | Switch the session set — system prompt **and** extensions, live |
| `/session` | Switch session, start a new one, rename, fork |
| `/session rename <title>` · `/rename [title]` | Rename (bare command asks in the composer) |
| `/fork` | Copy the conversation into a new session |
| `/edit` | Write the prompt in `$VISUAL`/`$EDITOR` — it is sent when the editor closes |
| `/fetch` | Fetch the model list from the provider's own API (same as `/model fetch`) |
| `/think [expand\|collapse] [all]` | Expand/collapse thinking blocks (bare `/think` toggles the last one) |
| `/tool [toggle\|expand\|collapse] [all]` | Expand/collapse tool call blocks (bare `/tool` toggles the last one, `all` covers the conversation) |
| `/tool group [toggle\|expand\|collapse] [all]` | Expand/collapse the `Tools · N` group nodes (reveals a collapsed `Working` ancestor) |
| `/work [toggle\|expand\|collapse] [all]` | Expand/collapse the `Working` segment nodes (bare `/work` toggles the last one) |
| `/timeout [30m\|reset]` · `/timeout tool 1h` | Watchdog values: idle (default target) or the tool guard; saved for this directory |
| `/settings` (alias of `/config`) | Same menu as `/config` |
| `/help` | List the commands — the chat's and goose's |

Anything else that starts with `/` belongs to **goose** and is sent to the agent as an ordinary
prompt, verbatim, so every command goose itself knows works from the composer: `/compact` (also
`/summarize`), `/clear`, `/status`, `/doctor`, `/goal <text>`, `/grind`, `/prompts`, `/prompt`,
`/skills`, and the slash commands goose builds from your recipes and skills. This is what goose's own
TUI does with a name it does not know, and it is why nothing is validated here — a command the chat
does not implement is not refused. `/compact` and `/clear` rewrite the conversation goose stores; the
transcript above is a client-side log and is **not** refreshed by them (goose's ACP server drops the
history-replaced event), so it stays the pre-command view — the status line's token count is the live
sign that the context really shrank. A command typed during a turn waits for it (queued, never
steered: goose only looks for a command in a turn's prompt).

### Keyboard shortcuts

| Key | Does |
|-----|------|
| `Ctrl+P` | the configuration menu (`/config`) |
| `Ctrl+O` | the model menu (`/model`) |
| `Ctrl+E` | the external editor (`/edit`) |
| `Ctrl+J` | a line break in the composer (`Shift+Enter` too, where the terminal reports it; `\` then Enter anywhere) |

Enter is a single `CR` byte, and `Shift+Enter` has no legacy encoding at all — without a keyboard protocol
it arrives looking exactly like Enter. The two that solve it are Kitty's CSI-u and xterm's
`modifyOtherKeys`, and pi-tui negotiates both at startup, so `Shift+Enter` does reach the app in the
terminals that speak them (VS Code's integrated terminal among them) and cannot exist in the ones that do
not (a legacy GNOME Terminal, xterm, Alacritty). `Ctrl+J` is `LF`, a byte of its own, so it inserts a line
in every terminal — that is why it is the one to remember. `\` followed by Enter is pi-tui's built-in
fallback for the rest: it deletes the backslash and breaks the line instead of sending, which also means a
real trailing `\` cannot be sent that way. And when a line break is not the point, `Ctrl+E` hands the whole
draft to `$EDITOR`.

`Ctrl+M` cannot be bound to the model menu: a terminal sends Enter as CR, which *is* Ctrl+M, so the
shortcut would fire every time you submit a prompt. `Ctrl+O` is the free equivalent.

`/edit` hands the terminal to `$VISUAL` (then `$EDITOR`, then `vi`) with the composer's draft as the
buffer, and sends whatever it finds when the editor exits cleanly — Esc out of the editor instead and
nothing is sent, the draft stays. The chat takes the alternate screen back afterwards.

Everything a command does is also reachable from the menus, and a set change, session switch or
fork is refused while a turn is running (provider/model switches are allowed and apply to the next
turn, and `/edit` works mid-turn — its buffer steers the running turn). The two keys that decide a
running turn are Enter (add to it, see steering above) and Esc (cancel it). Every menu — provider,
model, set, session, `/config` itself — carries a filter line: type to narrow the list by
**substring** (`flash` finds `deepseek-v4-flash`), Backspace widens it again, and the arrows, Enter
and Esc keep behaving exactly as before.

### Changing things live

- **provider / model** → `session/set_config_option`, provider first, because switching the provider
  resets the model to that provider's default. Works on new *and* resumed sessions.
- **set** → the set's system prompt plus the extension list, reconciled in place through
  `_goose/unstable/session/extensions/{list,add,remove}`. Switching to `Default` rebuilds the
  profile from `config.yaml` (goose has no "reset to profile" request), `None` empties the list.
- **session** → `session/load` replays history, then the current provider/model pair is re-applied and
  the set is reconciled, so every session in a project ends up with the configuration shown in the
  header. The picker only lists sessions of this project's directories.
- **rename / fork** → `_goose/unstable/session/rename` and `session/fork`; the fork is renamed
  `<title> (fork)` and configured like its parent.

Config values also move: the model list comes from `configOptions` goose reports, and when the
provider knows more models than goose does, **🔄 Fetch models from API** calls the provider's own
`GET {base_url}/v1/models` and offers the result in a searchable list. Picking a model that the
provider's JSON does not list records it there with the API's context limit, so the wizard sees it
too.

---

## Session sets

A **session set** is a YAML file at `~/.config/rossii/sets/<name>.yaml` that bundles a system
prompt and the extensions a session should have:

```yaml
title: My Set
systemPrompt: You are an expert in...
builtins: [developer, analyze, memory]                # bundled Goose builtins
extensions: [fetch]                                   # names from ~/.config/goose/config.yaml
stdioExtensions: ["mcpls --trust-project-config"]     # ad-hoc stdio commands
```

- `systemPrompt` → the agent's system prompt for the session.
- `builtins` → `--with-builtin` (and `{type:"builtin"}` entries in chat mode).
- `extensions` → names of extensions already configured in `~/.config/goose/config.yaml`
  (`fetch`, `mcpls`, `sigma`, …). `builtin`/`platform` become builtins, `stdio` becomes an MCP
  server with its resolved command and env, `streamable_http` becomes an HTTP MCP server.
- `stdioExtensions` → raw `[name:]command args` lines, run as stdio MCP servers.
- Sets are discoverable, creatable, editable and deletable from the wizard, and can be switched
  live from the chat.

#### None vs Default vs a set

| Choice | Result |
|--------|--------|
| **None** | A session with no extensions at all (`--no-profile` in classic mode, an empty `enabledExtensions` list in chat mode). Some Goose builds add their own `developer`; rossii tolerates it and never adds or removes it. |
| **Default** | Leave the profile alone — every extension enabled in `~/.config/goose/config.yaml` loads. |
| **&lt;set&gt;** | Exactly what the set lists, nothing else. |

The selected set is the **source of truth** for the system prompt: on resume the *current* set's
prompt is applied, and "None" explicitly clears any prompt stored in the session DB (Goose ≥ 1.55
persists it) instead of restoring the old one. Editing a set and resuming is enough to pick up the
change — there is no per-project snapshot.

**Why not recipes?** Recipes run through `goose run --recipe`, which creates a one-shot session with
no resume. Installed recipes are still discovered (`goose recipe list --format json`) and shown in
the wizard, but a set is what rossii launches.

---

## The wizard

Six steps, always seeded with the last answer in this project:

1. **session** — pick an existing session or create a new one
2. **session name** — type one, or press Enter for an auto-generated name
3. **set** — last used first (`❶`), then None, then history and the rest, plus create/manage sets
4. **provider** — history first, then alphabetical (`custom_*` providers only when their JSON exists)
5. **model** — last used (`✦`), history, configured models, manual input or fetch from the API
6. **launch** — summary and confirmation

**Pressing Enter on every step resumes with exactly the set, provider and model you used last** —
which makes the wizard a two-key affair in practice. Esc goes back one step.

Provider, model and set are remembered **per directory**, and everything else follows from that:
the quick modes and the live switcher reuse the same history.

---

## Quick modes

| Flag | What it does |
|------|--------------|
| `a` | Auto-resume the last session of this directory |
| `n` | New session with the last provider, model and set |
| `s` | Session picker only, then launch with the last provider/model/set |
| `m` / `w` | Without / with git worktree isolation |
| `ma` `ms` `mn` | The above, without worktrees |
| `wa` `ws` `wn` | The above, with worktrees forced on |
| `e` / `me` / `we` | Edit mode: roll a session back to an earlier message |

`a` and `n` skip the wizard entirely; in chat mode they also skip the confirmation, so the chat
opens immediately. In classic mode the "Launch Goose now?" prompt stays.

```bash
rossii a            # resume the last session here, chat opens right away
rossii n            # new session, chat opens right away
rossii s            # pick a session, then launch
rossii wa           # auto-resume with a git worktree

ROSSII_ACP_MODE=classic rossii n   # hand the terminal to the classic `goose session` TUI
```

---

## Providers, models, secrets

- Providers come from `~/.config/goose/config.yaml`; `custom_*` providers are read from
  `~/.config/goose/custom_providers/*.json` (engine, base URL, model list, context limits).
- Model lists come from Goose (`configOptions`) or from the provider's own `GET /v1/models`, with
  `context_limit` / `context_window` / `max_tokens` parsed when the API reports one. A model added
  from the chat is written back to the provider JSON with that limit and exported as
  `GOOSE_CONTEXT_LIMIT` for the session.
- **Ollama** is detected when it is running locally; models are listed with a tool-calling badge.
- API keys are read from the system keyring (libsecret), `~/.config/goose/secrets.yaml` and the
  environment. A missing key produces a hint naming the variable to set.
- `.goose/config.yaml` in the project (or the session's worktree) is loaded through
  `GOOSE_ADDITIONAL_CONFIG_FILES`, and `${VAR}` / `$VAR` references in it are resolved from Goose's
  secrets before the session starts.

---

## Git worktrees

New sessions can run in a dedicated worktree at `<repo>/.worktree/<name>` on a matching branch:

- resume detects the existing worktree and continues there, even when rossii is started from
  inside `<repo>/.worktree/<name>` (the main repo root is resolved, no nested worktrees);
- deleting a session removes the worktree; the branch is deleted only when all of its commits are
  already in the main checkout, so an unmerged branch is kept and named in the output;
- a worktree with uncommitted changes is never deleted silently: the delete dialog asks, and
  "keep" leaves both the session and its worktree untouched;
- stale registrations are pruned automatically;
- disabled outside a git repo, enabled per run with `w`/`wa`/`ws`/`wn`, or permanently with
  `{ "default_mode": "worktree" }` in `~/.config/rossii/config.json`.

---

## Diagnostics

```bash
rossii --version      # rossii version
rossii --help         # flags, quick modes and environment variables
rossii doctor         # why is it not working?
```

`doctor` prints one report: the resolved runtime, the installed goose and whether it supports
`acp`, the config and sessions-DB paths, enabled providers, session sets, session counts by type,
the worktree state (including worktrees with uncommitted changes), every `ROSSII_*` value in
effect, and the warnings the chat would print — an invalid `ROSSII_ACP_BLOCKS`, a bad timeout or
a legacy `CGOOSE_*` setting shows up here instead of failing silently. The sessions DB is opened
read-only with Bun's built-in SQLite; no `sqlite3` binary is required.

---

## Requirements and compatibility

- **Goose** with the `acp` subcommand. Without it, rossii prints a warning and falls back to the
  classic `goose session` TUI.
- The `_goose/unstable/*` requests rossii uses (system prompt, extension add/remove/list, rename)
  degrade into chat warnings on builds that lack them, so an older Goose still works with the
  features it has.
- **Bun** ≥ 1.x to run from source or build the binary. No `sqlite3` CLI is needed — sessions are
  read with Bun's built-in SQLite.
- Linux; macOS may work; Windows is unsupported.

The **release binary** is a Bun standalone executable: x86_64, linked against the system glibc,
with the whole Bun runtime embedded. That runtime is the artifact — rossii's own code is ~0.9 MB
of it — so the file's size follows the Bun that compiled it (83.4 MB for Bun 1.4.0, 105 MB for
1.4.4). It asks for the standard loader `/lib64/ld-linux-x86-64.so.2` and needs nothing beyond
glibc's own `libc`, `libm`, `libdl` and `libpthread`; its highest required symbol version is
`GLIBC_2.17`. Verified by running the release in clean containers:

| System | glibc | Result |
|--------|-------|--------|
| centos:7 | 2.17 | runs |
| debian:8 | 2.19 | runs |
| ubuntu:16.04 | 2.23 | runs |
| debian:11 | 2.31 | runs |
| alpine (musl) | musl | **no** — no glibc, no `/lib64/ld-linux-x86-64.so.2` |

What it will not do: run on **musl** distributions (Alpine, Void-musl, OpenWrt) — Bun cannot build
a fully static binary, its `bun-linux-x64-musl` target still wants `libc.musl` and `libstdc++` — or
on a CPU without AVX2, which the official x64 builds of Bun use. There is no ARM64 binary yet. On
those, run from source (`bun install && bun start`) with a Bun built for the machine.

`build.sh` guards the part that used to break silently: it refuses to emit a binary whose loader is
not `/lib64/ld-linux-x86-64.so.2` or that needs a C++/musl runtime, and prints the Bun that compiled
it. The released 2.0.2 … 3.0.0 binaries had asked for Homebrew's loader and started on no machine
but the one that built them.

---

## Environment variables

| Variable | Default | Meaning |
|----------|---------|---------|
| `ROSSII_ACP_MODE` | `acp` | `classic` hands the terminal to `goose session` instead of rossii's chat |
| `ROSSII_ACP_IDLE_TIMEOUT_MS` | `300000` | cancel a turn when the agent sends nothing for this long (`0` disables); beats `/timeout` and the saved value |
| `ROSSII_ACP_TOOL_TIMEOUT_MS` | `1800000` | the same while a tool call is still running (`0` = only the 4-hour cap) |
| `ROSSII_ACP_PROMPT_TIMEOUT_MS` | `14400000` | absolute cap on a single turn (`0` disables) |
| `ROSSII_ACP_STEER` | `1` | `0` disables steering: Enter during a turn adds nothing to it |
| `ROSSII_ACP_BLOCKS` | `closed` | when the thinking and tool blocks are open: `live` (1) \| `open` (2) \| `done` (3) \| `closed` (4) |
| `ROSSII_CHAT_MAIN_SCREEN` | unset | `1` renders the chat inline instead of on the alternate screen |
| `ROSSII_NO_WORKTREE` | set by default | `1` skips worktree creation |
| `ROSSII_FORCE_WORKTREE` | unset | `1` forces worktrees (overrides the above) |
| `ROSSII_DEBUG` | unset | `1` echoes `goose acp` stderr and the launch command |
| `GOOSE_PATH_ROOT` | `~/.local/share/goose` | where rossii looks for `sessions/sessions.db` (Goose honours the same variable) |

---

## How it works

```
rossii (Bun + pi-tui) ── stdio JSON-RPC 2.0 ──> goose acp
        │                                           │
        │  initialize / session/new | session/load   │
        │  session/prompt ⇄ session/update           │
        │  session/set_config_option                 │
        │  _goose/unstable/…  (goose extensions)     │
```

| Path | Role |
|------|------|
| `src/acp/client.ts` | ACP transport: spawn, JSON-RPC framing, request timeouts, agent→client handlers |
| `src/acp/chat.ts` | chat orchestrator: spawns the agent, builds the `ChatContext`, wires the modules |
| `src/acp/chat-context.ts` | the chat's shared state, themes, constants and `createChatContext` |
| `src/acp/chat-ui.ts` | layout, composer, keyboard, watchdogs, shutdown, agent exit |
| `src/acp/chat-io.ts` | prompt dispatch, steering, `/edit`, the turn lifecycle |
| `src/acp/chat-stream.ts` | `session/update` rendering: answers, thoughts, tool call blocks |
| `src/acp/chat-session.ts` | `initialize` + `session/new`\|`session/load` and the `/session` commands |
| `src/acp/chat-config.ts` | `/config` menus, the `/…` routing (goose's own commands go to the agent) and the model fetch |
| `src/acp/chat-extensions.ts` | the set's extension plan and its reconciliation against a live session |
| `src/acp/chat-handlers.ts` | agent→client requests: permission queue, `fs/read_text_file`, `fs/write_text_file` |
| `src/acp/custom.ts` | Goose's custom `_goose/unstable/*` requests |
| `src/acp/extensions.ts` | session set → ACP extension list (`planGooseExtensions`, `planProfileExtensions`, diffing) |
| `src/acp/session-config.ts` | provider/model through `session/set_config_option` |
| `src/acp/session-meta.ts` | `session/new` `_meta` (session title, client identity, extension list) |
| `src/acp/steer.ts` | steering a running turn: meta parsing and the Enter/queue decision |
| `src/acp/slash-commands.ts` | which `/…` is the chat's and which goes to goose (`/compact`, `/clear`, recipes, skills) |
| `src/acp/command-complete.ts` | the composer's `/…` completion menu: the chat's commands plus goose's announced ones |
| `src/acp/overlay.ts` | framed and searchable overlay components |
| `src/acp/block-mode.ts` | `ROSSII_ACP_BLOCKS`: when the thinking and tool blocks are open |
| `src/acp/turn-separator.ts` | the dashed rule (with the date/time) between two turns |
| `src/acp/hint-editor.ts` | the composer input: the `Editor` with the turn's key hints as a placeholder while empty |
| `src/acp/user-message.ts` | the user-message block (`▌` gutter, bold, wrapped) |
| `src/acp/thought.ts` | the collapsible thinking block (`/think`) |
| `src/acp/tool-call-block.ts` | the collapsible tool call block (`/tool`) |
| `src/acp/tool-call-content.ts` | the wire shapes behind a tool block (content, diffs, live output) |
| `src/acp/tools-group.ts` | the foldable `Tools · N` node grouping consecutive tool calls (`/tool group`) |
| `src/acp/working-group.ts` | the per-segment `Working` node wrapping thoughts and `Tools · N` groups (`/work`) |
| `src/acp/timeouts.ts` | turn watchdogs: parsing, precedence, the guard decision (pure) |
| `src/acp/timeout-state.ts` | which layer a watchdog value came from (env, project, set) |
| `src/launcher.ts` | shared launch preparation (worktree, env, secrets) and the classic mode |
| `src/index.ts` | CLI flags, mode resolution and the step loop (a thin `main`) |
| `src/wizard-steps.ts` | wizard steps 1–5 (session, name, set, provider, model) |
| `src/wizard-launch.ts` | launch-mode resolution (`a`/`n`/`s`) and the summary/launch step |
| `src/wizard-sessions.ts` | session deletion and the set create/manage wizards |

### Development

```bash
bun run check     # tsc
bun run test      # unit tests (extensions, session meta/config, steering, slash commands,
                  # sessions db, client, overlays) + real-git worktree integration tests
bun run acp:probe # raw ACP session against a real goose
bun run acp:smoke # AcpClient without the TUI
```

The probe scripts under `scripts/acp-*-probe.ts` (config options, config surface, fork) need a real
`goose acp` but no API key — they never send a prompt.

| Script | What it does |
|--------|--------------|
| `build.sh` | compiles a standalone binary (`./rossii`) with the Bun runtime embedded, and refuses one whose loader is not the system's |
| `install.sh` | installs source to `~/.local/lib/rossii/` and a launcher to `~/.local/bin/rossii` |
| `install-release.sh` | installs the latest release binary to `~/.local/bin/rossii` — what the curl one-liner runs |

Two UI toolkits meet here: the chat renders with [pi-tui](https://github.com/earendil-works/pi-tui),
the setup wizard still uses [Clack](https://github.com/natemoo-re/clack) prompts.

---

## Data locations

| What | Where |
|------|-------|
| Goose config | `~/.config/goose/config.yaml` |
| Custom providers | `~/.config/goose/custom_providers/*.json` |
| Secrets | system keyring · `~/.config/goose/secrets.yaml` · environment |
| Sessions (both UIs) | `~/.local/share/goose/sessions/sessions.db` |
| Session sets | `~/.config/rossii/sets/*.yaml` (legacy `.json` still read) |
| Per-project memory | `~/.config/rossii/projects/<dir>-<hash>.json` |
| rossii config | `~/.config/rossii/config.json` |
| Git worktrees | `<repo>/.worktree/<name>` |

---

## Legacy: before the ACP renderer

Up to v2.2 rossii was a Clack wizard that prepared the flags and launched `goose session` — the
setup workflow, with Goose's own TUI doing the talking.

The classic path still exists in the code: `ROSSII_ACP_MODE=classic` hands the terminal to
`goose session` with the same session sets, worktrees and per-project history.

---

## License

MIT. rossii is a personal project, provided as-is — the note at the top says what that means.
