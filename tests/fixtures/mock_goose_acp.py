#!/usr/bin/env python3
"""Mock `goose acp` agent that replays the wire stream of goose 1.64.0.

Shapes follow goose v1.64.0 sources:
  crates/goose/src/acp/server/tool_calls/conversion.rs   (tool_call / tool_call_update)
  crates/goose/src/acp/server/tool_calls/enrichment.rs   (LLM title, toolChainSummary)
  crates/goose/src/acp/server/tool_notifications.rs      (_meta.toolNotification)
  crates/goose-acp-types/src/custom_notifications.rs     (_goose/unstable/session/update)

Capabilities honoured:
  clientCapabilities._meta.goose.toolCallLabelEnrichment == true
      -> the mock also sends the LLM-style title update and
         `_meta.goose.toolChainSummary`, the way goose does when the client
         asks for label enrichment.
  otherwise
      -> only the default `shell · <command…>` titles are sent.

Usage (stdio, JSON-RPC 2.0):
  python3 -u tests/fixtures/mock_goose_acp.py
Or as the `goose` binary for the real TUI:
  PATH="$PWD/tests/fixtures/mockbin:$PATH" cargo run -- n
"""
import json
import sys

state = {"enrich": False, "sid": "mock-session-1"}
seq = {"live": 0}


def send(msg):
    sys.stdout.write(json.dumps(msg, ensure_ascii=False) + "\n")
    sys.stdout.flush()


def update(upd):
    send(
        {
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": state["sid"], "update": upd},
        }
    )


def goose_update(upd):
    """Goose-custom channel: rossii's AcpClient::dispatch_line drops it."""
    send(
        {
            "jsonrpc": "2.0",
            "method": "_goose/unstable/session/update",
            "params": {"sessionId": state["sid"], "update": upd},
        }
    )


def chunk(kind, mid, text):
    update(
        {
            "sessionUpdate": kind,
            "messageId": mid,
            "content": {"type": "text", "text": text},
        }
    )


OUT_1 = (
    "7:use rossii::acp::blocks::{ThoughtBlock, ToolCallBlock, ToolsGroup, WorkingChild, WorkingGroup};\n"
    "120:    let mut block = ToolCallBlock::new(BlockMode::Live);\n"
    "144:    let mut block = ToolCallBlock::new(BlockMode::Closed);\n"
    "159:    let mut block = ToolCallBlock::new(BlockMode::Live);\n"
    "173:fn tool(title: &str, status: &str) -> ToolCallBlock {\n"
)
OUT_2 = "running 5 tests\n...\ntest result: ok. 5 passed; 0 failed\n"


def goose_meta(tool_name="developer__shell", extension="developer"):
    return {"goose": {"toolCall": {"toolName": tool_name, "extensionName": extension}}}


def tool_call(call_id, command):
    first_line = command.splitlines()[0]
    detail = first_line if len(first_line) <= 60 else first_line[:57] + "…"
    update(
        {
            "sessionUpdate": "tool_call",
            "toolCallId": call_id,
            "title": f"shell · {detail}",
            "status": "pending",
            "rawInput": {"command": command},
            "_meta": goose_meta(),
        }
    )


def tool_notification(call_id, notification):
    update(
        {
            "sessionUpdate": "tool_call_update",
            "toolCallId": call_id,
            "status": "in_progress",
            "_meta": {"toolNotification": notification},
        }
    )


def tool_done(call_id, output):
    update(
        {
            "sessionUpdate": "tool_call_update",
            "toolCallId": call_id,
            "status": "completed",
            "content": [{"type": "content", "content": {"type": "text", "text": output}}],
            "rawOutput": {"stdout": output, "stderr": "", "exit_code": 0},
        }
    )


def turn():
    # ── model message m-1: thought + commentary + one tool request ──────────
    chunk(
        "agent_thought_chunk",
        "m-1",
        "Нужно найти тесты, которые проверяют рендер tool-блоков. Сначала посмотрю tests/tui_render.rs.",
    )
    chunk("agent_message_chunk", "m-1", "Посмотрю тесты рендера `ToolCallBlock`.\n")
    tool_call("call-1", 'rg -n "ToolCallBlock" tests/tui_render.rs | head -20')
    if state["enrich"]:
        # spawn_tool_title_enrichment: title-only update while the tool runs.
        update(
            {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call-1",
                "title": "Find ToolCallBlock render tests",
            }
        )
    update({"sessionUpdate": "tool_call_update", "toolCallId": "call-1", "status": "in_progress"})
    # Live output streamed while the shell runs.
    seq["live"] += 1
    tool_notification(
        "call-1",
        {
            "type": "live_output",
            "params": {
                "chunks": [{"stream": "stdout", "output": OUT_1.splitlines(True)[0]}],
                "sequence": seq["live"],
                "truncated": False,
            },
        },
    )
    # Progress notification (rossii ignores it today).
    tool_notification(
        "call-1",
        {
            "type": "progress",
            "params": {
                "progressToken": "call-1",
                "progress": 1.0,
                "total": 2.0,
                "message": "rg: 1 of 2 matches",
            },
        },
    )
    # Logging message notification (rossii ignores it today).
    tool_notification(
        "call-1",
        {
            "type": "message",
            "params": {
                "level": "info",
                "logger": "subagent:researcher",
                "data": {
                    "type": "subagent_tool_request",
                    "subagent_id": "session_1",
                    "tool_call": {"name": "developer__shell"},
                },
            },
        },
    )
    # Completion: goose restates the whole output in `content`, plus rawOutput.
    tool_done("call-1", OUT_1)
    if state["enrich"]:
        # spawn_chain_summary_enrichment.
        update(
            {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call-1",
                "_meta": {
                    "goose": {
                        "toolChainSummary": {
                            "summary": "Found the ToolCallBlock render tests",
                            "count": 1,
                        }
                    }
                },
            }
        )

    # ── m-2: commentary + second tool ───────────────────────────────────────
    chunk(
        "agent_thought_chunk",
        "m-2",
        "Тест `tool_block_shows_bar_detail_and_output` проверяет оба состояния блока. Запущу его.",
    )
    chunk("agent_message_chunk", "m-2", "Вывод получен. Запущу тест, который проверяет раскрытие блока.\n")
    tool_call("call-2", "cargo test --test tui_render tool_block")
    if state["enrich"]:
        update(
            {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call-2",
                "title": "Run the ToolCallBlock render tests",
            }
        )
    tool_done("call-2", OUT_2)
    if state["enrich"]:
        update(
            {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call-2",
                "_meta": {
                    "goose": {
                        "toolChainSummary": {
                            "summary": "Checked the ToolCallBlock render tests",
                            "count": 2,
                        }
                    }
                },
            }
        )

    # ── goose-custom channel (dropped by rossii's client today) ─────────────
    goose_update(
        {
            "sessionUpdate": "status_message",
            "status": {"type": "notice", "message": "Compaction complete"},
        }
    )
    goose_update(
        {
            "sessionUpdate": "usage_update",
            "used": 12000,
            "contextLimit": 200000,
            "accumulatedInputTokens": 5000,
            "accumulatedOutputTokens": 800,
        }
    )
    goose_update(
        {
            "sessionUpdate": "message_usage",
            "messageId": "m-3",
            "usage": {
                "inputTokens": 4300,
                "outputTokens": 120,
                "totalTokens": 4420,
                "elapsedMs": 2100,
                "timeToFirstTokenMs": 450,
            },
        }
    )

    # ── m-3: final answer, no more tools ────────────────────────────────────
    chunk(
        "agent_message_chunk",
        "m-3",
        "Готово: тесты рендера tool-блоков проходят. Свёрнутый блок показывает команду, "
        "раскрытый — команду и вывод инструмента.\n",
    )


def main():
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        msg = json.loads(line)
        method = msg.get("method")
        if method == "initialize":
            caps = (
                msg.get("params", {})
                .get("clientCapabilities", {})
                .get("_meta", {})
                .get("goose", {})
            )
            state["enrich"] = bool(caps.get("toolCallLabelEnrichment"))
            send(
                {
                    "jsonrpc": "2.0",
                    "id": msg["id"],
                    "result": {
                        "protocolVersion": 1,
                        "agentCapabilities": {"loadSession": True},
                        "authMethods": [],
                    },
                }
            )
        elif method in ("session/new", "session/load", "session/fork"):
            send(
                {
                    "jsonrpc": "2.0",
                    "id": msg["id"],
                    "result": {"sessionId": state["sid"], "configOptions": []},
                }
            )
        elif method == "session/prompt":
            prompt_text = "".join(
                item.get("text", "")
                for item in msg.get("params", {}).get("prompt", [])
                if item.get("type") == "text"
            )
            update(
                {
                    "sessionUpdate": "user_message_chunk",
                    "messageId": "u-1",
                    "content": {"type": "text", "text": prompt_text},
                }
            )
            turn()
            send(
                {
                    "jsonrpc": "2.0",
                    "id": msg["id"],
                    "result": {"stopReason": "end_turn"},
                }
            )
        elif method is not None and "id" in msg:
            # Any other request (config/session helpers) → empty result.
            send({"jsonrpc": "2.0", "id": msg["id"], "result": {}})


if __name__ == "__main__":
    main()
