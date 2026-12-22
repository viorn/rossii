//! Unit tests for the pure ACP core modules (ports of `scripts/acp-*.ts`).

use rossii::acp::block_mode::{
    BLOCK_MODE_ENV, BlockMode, DEFAULT_BLOCK_MODE, ends_expanded, parse_block_mode, starts_expanded,
    tool_ends_expanded, tool_starts_expanded,
};
use rossii::acp::session_meta::{NewSessionMetaOptions, new_session_meta};
use rossii::acp::slash_commands::{
    HISTORY_REWRITE_COMMANDS, GooseCommand, command_rewrites_history, format_goose_command_names,
    normalize_command_name, parse_available_commands,
};
use rossii::acp::steer::{
    QueueReason, RunIdMeta, SteerErrorKind, SteerInput, SteerPlan, active_run_id_from_meta,
    classify_steer_error, plan_steer, queued_steer_id_from_meta, steer_chunk_id,
};
use rossii::acp::timeouts::{
    DEFAULT_IDLE_TIMEOUT_MS, DEFAULT_TOOL_TIMEOUT_MS, DEFAULT_TURN_TIMEOUT_MS, IDLE_TIMEOUT_ENV,
    IdleGuardDecision, IdleGuardInput, ResolvedTimeout, TimeoutAction, TimeoutKind, TimeoutLayers,
    TimeoutSource, describe_timeout, format_duration, parse_timeout_command, parse_timeout_spec,
    plan_idle_action, resolve_timeout, resolve_timeout_ms,
};
use rossii::acp::token_speed::{
    CHARS_PER_TOKEN, MIN_SPEED_WINDOW_MS, estimate_tokens, format_token_speed, tokens_per_second,
};
use serde_json::{Value, json};

// ─── session_meta ───────────────────────────────────────────────────────────

#[test]
fn session_meta_keys_are_top_level_never_wrapped() {
    let meta = new_session_meta(NewSessionMetaOptions {
        session_title: Some("my-session".into()),
        enabled_extensions: None,
        client: None,
    });
    assert!(meta.get("goose").is_none(), "no goose wrapper");
    assert_eq!(meta["client"], "rossii");
    assert_eq!(meta["sessionTitle"], "my-session");
}

#[test]
fn session_meta_never_sends_provider() {
    let meta = new_session_meta(NewSessionMetaOptions {
        session_title: Some("s".into()),
        enabled_extensions: Some(vec![]),
        client: None,
    });
    assert!(meta.get("provider").is_none());
}

#[test]
fn session_meta_omits_optional_keys() {
    let meta = new_session_meta(NewSessionMetaOptions::default());
    assert_eq!(meta, json!({"client": "rossii"}));
    assert_eq!(meta.as_object().unwrap().len(), 1);
}

#[test]
fn session_meta_empty_extension_list_survives() {
    let meta = new_session_meta(NewSessionMetaOptions {
        enabled_extensions: Some(vec![]),
        ..Default::default()
    });
    assert!(meta.get("enabledExtensions").is_some());
    assert_eq!(meta["enabledExtensions"], json!([]));
}

#[test]
fn session_meta_passes_extensions_through() {
    let extensions = vec![
        json!({"type": "builtin", "name": "developer"}),
        json!({"type": "mcp", "name": "fetch", "server": {"type": "stdio", "name": "fetch", "command": "uvx", "args": []}}),
    ];
    let meta = new_session_meta(NewSessionMetaOptions {
        enabled_extensions: Some(extensions.clone()),
        ..Default::default()
    });
    assert_eq!(meta["enabledExtensions"], json!(extensions));
}

#[test]
fn session_meta_empty_title_is_omitted() {
    let meta = new_session_meta(NewSessionMetaOptions {
        session_title: Some(String::new()),
        ..Default::default()
    });
    assert_eq!(meta, json!({"client": "rossii"}));
}

// ─── steer ──────────────────────────────────────────────────────────────────

#[test]
fn active_run_id_string_and_null_and_absent() {
    assert_eq!(
        active_run_id_from_meta(&json!({"goose": {"activeRunId": "run_3940b6e2-1b40"}})),
        RunIdMeta::Id("run_3940b6e2-1b40".into())
    );
    assert_eq!(
        active_run_id_from_meta(&json!({"goose": {"activeRunId": null}})),
        RunIdMeta::Cleared
    );
    assert_eq!(active_run_id_from_meta(&json!({"goose": {"title": "x"}})), RunIdMeta::Absent);
    assert_eq!(active_run_id_from_meta(&json!({})), RunIdMeta::Absent);
    assert_eq!(active_run_id_from_meta(&Value::Null), RunIdMeta::Absent);
    assert_eq!(
        active_run_id_from_meta(&json!({"goose": {"activeRunId": 42}})),
        RunIdMeta::Absent
    );
    assert_eq!(
        active_run_id_from_meta(&json!({"goose": "run_x"})),
        RunIdMeta::Absent
    );
}

#[test]
fn queued_steer_id_ack() {
    assert_eq!(
        queued_steer_id_from_meta(&json!({
            "goose": {"queuedSteer": {"messageId": "steer_c1bb6831", "runId": "run_3940"}}
        })),
        Some("steer_c1bb6831".to_string())
    );
    assert_eq!(
        queued_steer_id_from_meta(&json!({"goose": {"activeRunId": "run_x"}})),
        None
    );
    assert_eq!(queued_steer_id_from_meta(&json!({"goose": {"queuedSteer": {}}})), None);
    assert_eq!(
        queued_steer_id_from_meta(&json!({"goose": {"queuedSteer": {"messageId": 7}}})),
        None
    );
    assert_eq!(queued_steer_id_from_meta(&Value::Null), None);
}

#[test]
fn steer_chunk_id_delivery() {
    assert_eq!(
        steer_chunk_id(&json!({
            "sessionUpdate": "user_message_chunk",
            "content": {"type": "text", "text": "ADDITIONAL CONTEXT"},
            "_meta": {"goose": {"messageId": "steer_c1bb6831", "steer": true}}
        })),
        Some("steer_c1bb6831".to_string())
    );
    assert_eq!(
        steer_chunk_id(&json!({"_meta": {"goose": {"messageId": "gen_1"}}})),
        None
    );
    assert_eq!(
        steer_chunk_id(&json!({"_meta": {"goose": {"steer": false, "messageId": "x"}}})),
        None
    );
    assert_eq!(
        steer_chunk_id(&json!({"_meta": {"goose": {"steer": true}}})),
        None
    );
}

#[test]
fn classify_steer_errors() {
    assert_eq!(
        classify_steer_error("Method not found (code -32601)"),
        SteerErrorKind::Unsupported
    );
    assert_eq!(
        classify_steer_error("method not found: _goose/unstable/session/steer (code -32601)"),
        SteerErrorKind::Unsupported
    );
    assert_eq!(
        classify_steer_error("no active run to steer (code -32603)"),
        SteerErrorKind::NoActiveRun
    );
    assert_eq!(
        classify_steer_error(
            "invalid params: expectedRunId does not match (code -32602): {\"expectedRunId\":\"run_a\",\"actualRunId\":\"run_b\"}"
        ),
        SteerErrorKind::NoActiveRun
    );
    assert_eq!(
        classify_steer_error(
            "session already has active run `run_3940`; use _goose/unstable/session/steer (code -32602)"
        ),
        SteerErrorKind::NoActiveRun
    );
    assert_eq!(
        classify_steer_error("prompt must not be empty (code -32602)"),
        SteerErrorKind::Other
    );
    assert_eq!(
        classify_steer_error("goose acp exited (code 1)"),
        SteerErrorKind::Other
    );
}

fn plan(busy: bool, run_id: Option<&str>, steer_supported: bool, text: &str) -> SteerPlan {
    plan_steer(SteerInput {
        busy,
        run_id: run_id.map(str::to_string),
        steer_supported,
        text: text.to_string(),
    })
}

#[test]
fn plan_steer_rules() {
    assert_eq!(
        plan(true, Some("run_1"), true, "hello"),
        SteerPlan::Steer {
            expected_run_id: "run_1".into()
        }
    );
    assert_eq!(
        plan(true, None, true, "hello"),
        SteerPlan::Queue {
            reason: QueueReason::NoActiveRun
        }
    );
    assert_eq!(
        plan(true, Some("run_1"), false, "hello"),
        SteerPlan::Queue {
            reason: QueueReason::Unsupported
        }
    );
    assert_eq!(plan(false, None, true, "hello"), SteerPlan::Idle);
    assert_eq!(plan(false, Some("run_stale"), true, "hello"), SteerPlan::Idle);
    assert_eq!(plan(false, None, true, "/think expand"), SteerPlan::Command);
    assert_eq!(plan(true, Some("run_1"), true, "/think expand"), SteerPlan::Command);
    assert_eq!(
        plan(true, Some("run_1"), false, "/config"),
        SteerPlan::Command
    );
    assert_eq!(
        plan(true, Some("run_1"), true, " not a command"),
        SteerPlan::Steer {
            expected_run_id: "run_1".into()
        }
    );
}

// ─── block_mode ─────────────────────────────────────────────────────────────

#[test]
fn block_mode_defaults() {
    assert_eq!(DEFAULT_BLOCK_MODE, BlockMode::OpenWithoutTools);
    assert_eq!(parse_block_mode(None).mode, BlockMode::OpenWithoutTools);
    assert_eq!(parse_block_mode(Some("")).mode, BlockMode::OpenWithoutTools);
    assert!(parse_block_mode(Some("   ")).invalid.is_none());
}

#[test]
fn block_mode_names_digits_aliases() {
    for (word, mode) in [
        ("live", BlockMode::Live),
        ("open", BlockMode::Open),
        ("open-without-tools", BlockMode::OpenWithoutTools),
        ("done", BlockMode::Done),
        ("closed", BlockMode::Closed),
    ] {
        let resolved = parse_block_mode(Some(word));
        assert_eq!(resolved.mode, mode, "{word}");
        assert!(resolved.invalid.is_none());
    }
    assert_eq!(parse_block_mode(Some("  CLOSED ")).mode, BlockMode::Closed);
    assert_eq!(parse_block_mode(Some("Done")).mode, BlockMode::Done);
    for (digit, mode) in [
        ("1", BlockMode::Live),
        ("2", BlockMode::Open),
        ("3", BlockMode::Done),
        ("4", BlockMode::Closed),
    ] {
        let resolved = parse_block_mode(Some(digit));
        assert_eq!(resolved.mode, mode);
        assert!(resolved.invalid.is_none());
    }
    assert_eq!(parse_block_mode(Some("  OPEN-WITHOUT-TOOLS ")).mode, BlockMode::OpenWithoutTools);
    assert_eq!(parse_block_mode(Some("expanded")).mode, BlockMode::Open);
    assert_eq!(parse_block_mode(Some("finished")).mode, BlockMode::Done);
    assert_eq!(parse_block_mode(Some("collapsed")).mode, BlockMode::Closed);
}

#[test]
fn block_mode_typo_warns_and_falls_back() {
    let resolved = parse_block_mode(Some("opne"));
    assert_eq!(resolved.mode, DEFAULT_BLOCK_MODE);
    let warning = resolved.invalid.expect("warning");
    assert!(warning.contains(BLOCK_MODE_ENV));
    assert!(warning.contains("opne"));
    assert!(warning.contains("closed"));
    assert!(warning.contains("open-without-tools"));
    assert!(warning.ends_with("— using open-without-tools"));

    assert_eq!(parse_block_mode(Some("5")).mode, DEFAULT_BLOCK_MODE);
    assert!(parse_block_mode(Some("5")).invalid.is_some());
    assert!(parse_block_mode(Some("0")).invalid.is_some());
}

#[test]
fn block_mode_predicates() {
    let modes = [
        BlockMode::Live,
        BlockMode::Open,
        BlockMode::OpenWithoutTools,
        BlockMode::Done,
        BlockMode::Closed,
    ];
    let starts: Vec<bool> = modes.iter().copied().map(starts_expanded).collect();
    let ends: Vec<bool> = modes.iter().copied().map(ends_expanded).collect();
    assert_eq!(starts, vec![true, true, true, false, false]);
    assert_eq!(ends, vec![false, true, true, true, false]);
    for mode in [BlockMode::Open, BlockMode::OpenWithoutTools, BlockMode::Closed] {
        assert_eq!(starts_expanded(mode), ends_expanded(mode));
    }

    // Individual tool calls stay collapsed in open-without-tools.
    let tool_starts: Vec<bool> = modes.iter().copied().map(tool_starts_expanded).collect();
    let tool_ends: Vec<bool> = modes.iter().copied().map(tool_ends_expanded).collect();
    assert_eq!(tool_starts, vec![true, true, false, false, false]);
    assert_eq!(tool_ends, vec![false, true, false, true, false]);
}

// ─── token_speed ────────────────────────────────────────────────────────────

#[test]
fn estimate_tokens_divides_by_ratio() {
    assert_eq!(estimate_tokens(0.0), 0.0);
    assert_eq!(estimate_tokens(-5.0), 0.0);
    assert_eq!(estimate_tokens(CHARS_PER_TOKEN * 10.0), 10.0);
    assert_eq!(estimate_tokens(f64::NAN), 0.0);
}

#[test]
fn tokens_per_second_window_rules() {
    assert_eq!(tokens_per_second(3600.0, 0.0), None);
    assert_eq!(tokens_per_second(3600.0, MIN_SPEED_WINDOW_MS - 1.0), None);
    assert_eq!(tokens_per_second(0.0, 10_000.0), None);
    assert_eq!(tokens_per_second(f64::NAN, 10_000.0), None);
}

#[test]
fn tokens_per_second_math() {
    assert_eq!(tokens_per_second(3600.0, 1000.0), Some(1000.0));
    assert_eq!(tokens_per_second(3600.0, 500.0), Some(2000.0));
    assert_eq!(tokens_per_second(720.0, 2000.0), Some(100.0));
}

#[test]
fn format_token_speed_marks_estimate() {
    assert_eq!(format_token_speed(None), "");
    assert_eq!(format_token_speed(Some(0.0)), "");
    assert_eq!(format_token_speed(Some(-3.0)), "");
    assert_eq!(format_token_speed(Some(f64::NAN)), "");
    assert_eq!(format_token_speed(Some(42.4)), "⚡ ~42 tok/s");
    assert_eq!(format_token_speed(Some(4.24)), "⚡ ~4.2 tok/s");
}

// ─── slash_commands ─────────────────────────────────────────────────────────

const ANNOUNCED: &[(&str, &str)] = &[
    ("prompts", "List available prompt templates"),
    ("prompt", "Load a prompt template"),
    ("compact", "Compact the conversation history"),
    ("clear", "Clear the conversation history"),
    ("skills", "List available skills"),
    ("doctor", "Run diagnostics"),
    ("goal", "Set a goal for the agent"),
    ("grind", "Work on a goal"),
    ("status", "Show session status"),
];

fn announced_value() -> Value {
    Value::Array(
        ANNOUNCED
            .iter()
            .map(|(name, desc)| json!({"name": name, "description": desc}))
            .collect(),
    )
}

#[test]
fn parse_announced_commands() {
    let commands = parse_available_commands(&announced_value());
    assert_eq!(commands.len(), 9);
    let names: Vec<&str> = commands.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "prompts", "prompt", "compact", "clear", "skills", "doctor", "goal", "grind", "status"
        ]
    );
    assert_eq!(
        commands[2].description.as_deref(),
        Some("Compact the conversation history")
    );
}

#[test]
fn normalize_command_names() {
    assert_eq!(normalize_command_name("/Compact"), "compact");
    assert_eq!(normalize_command_name("  /Review  "), "review");
    assert_eq!(normalize_command_name("compact"), "compact");
    assert_eq!(normalize_command_name("//x"), "x");
}

#[test]
fn recipe_with_slash_is_normalized() {
    let commands = parse_available_commands(&json!([{"name": "/review", "description": "recipe"}]));
    assert_eq!(
        commands,
        vec![GooseCommand {
            name: "review".into(),
            description: Some("recipe".into())
        }]
    );
}

#[test]
fn malformed_commands_are_dropped() {
    let commands = parse_available_commands(&json!([
        {"name": "compact"},
        {"description": "no name"},
        {"name": "   "},
        "compact",
        null,
        42
    ]));
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "compact");
    assert_eq!(parse_available_commands(&Value::Null), vec![]);
    assert_eq!(parse_available_commands(&json!("compact")), vec![]);
}

#[test]
fn history_rewrite_commands() {
    for text in ["/compact", "/clear", "/summarize"] {
        assert!(command_rewrites_history(text), "{text}");
    }
    assert!(HISTORY_REWRITE_COMMANDS.contains(&"summarize"));
    for text in ["/status", "/doctor", "/skills", "/goal ship it", "/prompts"] {
        assert!(!command_rewrites_history(text), "{text}");
    }
    assert!(command_rewrites_history("  /Compact  "));
    assert!(command_rewrites_history("/CLEAR"));
    assert!(command_rewrites_history("/compact now"));
    assert!(!command_rewrites_history("/compactness"));
    assert!(!command_rewrites_history("/clear-list"));
    assert!(!command_rewrites_history("/"));
    assert!(!command_rewrites_history("not a command"));
}

#[test]
fn help_line_lists_names() {
    let commands = parse_available_commands(&announced_value());
    assert_eq!(
        format_goose_command_names(&commands),
        "prompts, prompt, compact, clear, skills, doctor, goal, grind, status"
    );
    assert_eq!(format_goose_command_names(&[]), "");
}

// ─── timeouts: formatting / parsing ─────────────────────────────────────────

#[test]
fn format_duration_units() {
    assert_eq!(format_duration(0), "off");
    assert_eq!(format_duration(45_000), "45s");
    assert_eq!(format_duration(300_000), "5m");
    assert_eq!(format_duration(5_400_000), "1h 30m");
    assert_eq!(format_duration(DEFAULT_TURN_TIMEOUT_MS), "4h");
}

#[test]
fn parse_timeout_spec_valid() {
    assert_eq!(parse_timeout_spec("90s"), Ok(90_000));
    assert_eq!(parse_timeout_spec("30m"), Ok(1_800_000));
    assert_eq!(parse_timeout_spec("2h"), Ok(7_200_000));
    assert_eq!(parse_timeout_spec("600000"), Ok(600_000));
    assert_eq!(parse_timeout_spec("250ms"), Ok(250));
    assert_eq!(parse_timeout_spec("1.5h"), Ok(5_400_000));
    assert_eq!(parse_timeout_spec("off"), Ok(0));
    assert_eq!(parse_timeout_spec(" OFF "), Ok(0));
}

#[test]
fn parse_timeout_spec_junk_is_error() {
    for bad in ["", "  ", "soon", "5 minutes", "-30m", "m30"] {
        assert!(parse_timeout_spec(bad).is_err(), "{bad:?} should not parse");
    }
}

#[test]
fn parse_timeout_command_rules() {
    let show = parse_timeout_command(&[]).unwrap();
    assert_eq!(show.kind, TimeoutKind::Both);
    assert_eq!(show.action, TimeoutAction::Show);
    assert_eq!(show.ms, None);

    let bare = parse_timeout_command(&["30m".into()]).unwrap();
    assert_eq!(bare.kind, TimeoutKind::Idle);
    assert_eq!(bare.action, TimeoutAction::Set);
    assert_eq!(bare.ms, Some(1_800_000));

    let tool = parse_timeout_command(&["tool".into(), "1h".into()]).unwrap();
    assert_eq!(tool.kind, TimeoutKind::Tool);
    assert_eq!(tool.action, TimeoutAction::Set);
    assert_eq!(tool.ms, Some(3_600_000));

    let idle = parse_timeout_command(&["idle".into(), "90s".into()]).unwrap();
    assert_eq!(idle.kind, TimeoutKind::Idle);
    assert_eq!(idle.ms, Some(90_000));

    let reset = parse_timeout_command(&["reset".into()]).unwrap();
    assert_eq!(reset.kind, TimeoutKind::Both);
    assert_eq!(reset.action, TimeoutAction::Reset);

    let reset_tool = parse_timeout_command(&["reset".into(), "tool".into()]).unwrap();
    assert_eq!(reset_tool.kind, TimeoutKind::Tool);
    assert_eq!(reset_tool.action, TimeoutAction::Reset);

    let bad_reset = parse_timeout_command(&["reset".into(), "everything".into()]);
    assert!(bad_reset.unwrap_err().contains("takes \"idle\" or \"tool\""));

    let missing = parse_timeout_command(&["tool".into()]).unwrap_err();
    assert!(missing.contains("needs a value"), "{missing}");
    let junk = parse_timeout_command(&["banana".into()]).unwrap_err();
    assert!(junk.contains("not a timeout"), "{junk}");
}

// ─── timeouts: precedence / describe / guard ────────────────────────────────

const PROJECT_IDLE: u64 = 1_800_000;
const SET_IDLE: u64 = 3_600_000;

fn idle_with(env: Option<&str>, project: Option<u64>, set: Option<u64>) -> ResolvedTimeout {
    resolve_timeout(TimeoutLayers {
        env: env.map(str::to_string),
        env_name: IDLE_TIMEOUT_ENV.into(),
        project,
        set,
        fallback_ms: DEFAULT_IDLE_TIMEOUT_MS,
    })
}

#[test]
fn timeout_precedence_env_over_project_over_set_over_default() {
    let resolved = idle_with(Some("600000"), Some(PROJECT_IDLE), Some(SET_IDLE));
    assert_eq!(resolved.ms, 600_000);
    assert_eq!(resolved.source, TimeoutSource::Env);
    assert_eq!(resolved.env.as_deref(), Some(IDLE_TIMEOUT_ENV));
    let overridden = resolved.overridden.expect("overridden");
    assert_eq!(overridden.ms, PROJECT_IDLE);
    assert_eq!(overridden.source, TimeoutSource::Project);

    let by_project = idle_with(None, Some(PROJECT_IDLE), Some(SET_IDLE));
    assert_eq!(by_project.ms, PROJECT_IDLE);
    assert_eq!(by_project.source, TimeoutSource::Project);
    assert!(by_project.overridden.is_none());

    let by_set = idle_with(None, None, Some(SET_IDLE));
    assert_eq!(by_set.ms, SET_IDLE);
    assert_eq!(by_set.source, TimeoutSource::Set);

    let fallback = idle_with(None, None, None);
    assert_eq!(fallback.ms, DEFAULT_IDLE_TIMEOUT_MS);
    assert_eq!(fallback.source, TimeoutSource::Default);
}

#[test]
fn malformed_env_is_reported_and_does_not_win() {
    let resolved = idle_with(Some("5m"), Some(PROJECT_IDLE), None);
    assert_eq!(resolved.ms, PROJECT_IDLE);
    assert_eq!(resolved.source, TimeoutSource::Project);
    let invalid = resolved.invalid.expect("invalid warning");
    assert!(invalid.contains(&format!("{IDLE_TIMEOUT_ENV}=\"5m\"")));
    assert!(invalid.contains("ignored"));

    let disabled = idle_with(Some("0"), Some(PROJECT_IDLE), None);
    assert_eq!(disabled.ms, 0);
    assert_eq!(disabled.source, TimeoutSource::Env);
}

#[test]
fn resolve_timeout_ms_single_layer() {
    let resolved = resolve_timeout_ms(Some("  "), 5, "X");
    assert_eq!(resolved.ms, 5);
    assert!(resolved.invalid.is_none());
    let junk = resolve_timeout_ms(Some("5m"), 5, "ROSSII_ACP_IDLE_TIMEOUT_MS");
    assert_eq!(junk.ms, 5);
    assert!(
        junk.invalid
            .unwrap()
            .contains("ROSSII_ACP_IDLE_TIMEOUT_MS=\"5m\"")
    );
    assert!(DEFAULT_IDLE_TIMEOUT_MS > 0 && DEFAULT_TURN_TIMEOUT_MS > DEFAULT_IDLE_TIMEOUT_MS);
    assert!(DEFAULT_TOOL_TIMEOUT_MS > DEFAULT_IDLE_TIMEOUT_MS);
}

#[test]
fn describe_timeout_names_layer_and_shadowed_value() {
    assert_eq!(describe_timeout(&idle_with(None, None, None)), "5m (default)");
    assert_eq!(
        describe_timeout(&idle_with(None, Some(PROJECT_IDLE), None)),
        "30m (project)"
    );
    assert_eq!(
        describe_timeout(&idle_with(Some("600000"), Some(PROJECT_IDLE), None)),
        format!("10m (env {IDLE_TIMEOUT_ENV}; project 30m is ignored)")
    );
    assert_eq!(
        describe_timeout(&idle_with(Some("1800000"), Some(PROJECT_IDLE), None)),
        format!("30m (env {IDLE_TIMEOUT_ENV})")
    );
}

const NOW: u64 = 100_000_000;

fn guard(overrides: impl FnOnce(&mut IdleGuardInput)) -> IdleGuardDecision {
    let mut input = IdleGuardInput {
        now: NOW,
        last_activity: NOW - 6 * 60_000,
        busy: true,
        has_session: true,
        exiting: false,
        agent_dead: false,
        cancel_requested: false,
        awaiting_user: false,
        running_tool: None,
        idle_ms: DEFAULT_IDLE_TIMEOUT_MS,
        tool_ms: DEFAULT_TOOL_TIMEOUT_MS,
    };
    overrides(&mut input);
    plan_idle_action(&input)
}

#[test]
fn idle_guard_cancels_on_real_silence() {
    match guard(|_| {}) {
        IdleGuardDecision::Cancel { reason } => {
            assert!(
                reason.contains("no agent activity for 6m — cancelling the turn"),
                "{reason}"
            );
        }
        other => panic!("expected cancel, got {other:?}"),
    }
}

#[test]
fn idle_guard_waits_for_permission_and_running_tools() {
    assert_eq!(
        guard(|g| g.awaiting_user = true),
        IdleGuardDecision::Wait
    );
    assert_eq!(
        guard(|g| g.running_tool = Some("sleep 600".into())),
        IdleGuardDecision::Wait
    );
    match guard(|g| {
        g.running_tool = Some("sleep 600".into());
        g.last_activity = NOW - 31 * 60_000;
    }) {
        IdleGuardDecision::Cancel { reason } => {
            assert!(
                reason
                    .contains("tool \"sleep 600\" produced no output for 31m — cancelling the turn"),
                "{reason}"
            );
        }
        other => panic!("expected cancel, got {other:?}"),
    }
}

#[test]
fn idle_guard_zero_thresholds_disable_checks() {
    assert_eq!(
        guard(|g| {
            g.running_tool = Some("sleep 600".into());
            g.tool_ms = 0;
            g.last_activity = NOW - 3 * 3_600_000;
        }),
        IdleGuardDecision::Wait
    );
    assert_eq!(
        guard(|g| {
            g.idle_ms = 0;
            g.last_activity = NOW - 3 * 3_600_000;
        }),
        IdleGuardDecision::Wait
    );
}

#[test]
fn idle_guard_never_fires_when_not_applicable() {
    assert_eq!(guard(|g| g.busy = false), IdleGuardDecision::Wait);
    assert_eq!(guard(|g| g.has_session = false), IdleGuardDecision::Wait);
    assert_eq!(guard(|g| g.agent_dead = true), IdleGuardDecision::Wait);
    assert_eq!(guard(|g| g.exiting = true), IdleGuardDecision::Wait);
    assert_eq!(guard(|g| g.cancel_requested = true), IdleGuardDecision::Wait);
}
