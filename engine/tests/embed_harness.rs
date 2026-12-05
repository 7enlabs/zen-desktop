//! Embed-seam step 2 F: harness for the embedded run path.
//!
//! The subprocess path is pinned by `contract_harness.rs` (DV-4). This
//! harness pins the embedded path against the same `DesktopEvent`
//! contract, in two layers:
//!
//! - Parity: for every event both paths can produce, the embedded
//!   translation (`embed_run::translate_event` on an `AgentEvent`) and
//!   the subprocess projection (`stream_json::to_desktop_events` on the
//!   equivalent stream-json line) yield the same `DesktopEvent`.
//! - Scenarios: whole runs through `run_embedded_task_with` with a
//!   scripted backend, asserting event order, exactly one `SessionEnd`,
//!   and the outcome mapping (success, fallback, permission denial,
//!   budget stop, max turns, preflight failure).
//!
//! Run: `cargo test --locked --features embedded --test embed_harness`
//! Scenario table: add `-- --nocapture` (test `harness_inventory_report`).
#![cfg(feature = "embedded")]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::Value;
use zen_core::{
    AgentEvent, ChatMessage, ChatRequest, ChatResponse, EventSink, FunctionCall, GateOutcome,
    LlmBackend, PermissionDenial, Tool, ToolCall, ToolContext, ToolOutput, ToolRegistry, Usage,
};
use zen_engine::embed_run::{run_embedded_task_with, translate_event};
use zen_engine::events::{DesktopEvent, DesktopEventSink, RecordingSink, ToolCallInfo};
use zen_engine::stream_json::{parse_stream_json, to_desktop_events, CliExit};
use zen_engine::{CliRunHandle, RunOptions};

// ---------------------------------------------------------------------------
// Parity layer: embedded translation vs subprocess projection
// ---------------------------------------------------------------------------

/// The single DesktopEvent the subprocess path projects from one
/// stream-json line.
fn subprocess_event(line: &str) -> DesktopEvent {
    let lines = parse_stream_json(line).unwrap_or_else(|e| panic!("parse {line}: {e}"));
    assert_eq!(lines.len(), 1, "one line in, one record: {line}");
    let events = to_desktop_events(&lines[0]);
    assert_eq!(events.len(), 1, "one DesktopEvent expected: {line}");
    events.into_iter().next().unwrap()
}

/// Assert both paths produce `expected` for the same situation.
fn assert_parity(name: &str, agent_event: AgentEvent, line: &str, expected: DesktopEvent) {
    let embedded = translate_event(&agent_event)
        .unwrap_or_else(|| panic!("{name}: embedded translation dropped the event"));
    assert_eq!(embedded, expected, "{name}: embedded translation");
    let subprocess = subprocess_event(line);
    assert_eq!(subprocess, expected, "{name}: subprocess projection");
}

#[test]
fn parity_assistant_text() {
    assert_parity(
        "assistant text",
        AgentEvent::Assistant {
            message: ChatMessage::assistant(Some("Tôi sẽ đọc file cấu hình trước.".into()), None),
            parent_tool_use_id: None,
        },
        r#"{"v":1,"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Tôi sẽ đọc file cấu hình trước."}]}}"#,
        DesktopEvent::AssistantMessage {
            text: Some("Tôi sẽ đọc file cấu hình trước.".into()),
            tool_calls: vec![],
            parent_tool_use_id: None,
        },
    );
}

#[test]
fn parity_assistant_tool_call() {
    let args = r#"{"path":"tauri.conf.json"}"#;
    assert_parity(
        "assistant tool call",
        AgentEvent::Assistant {
            message: ChatMessage::assistant(
                Some("Đọc file:".into()),
                Some(vec![ToolCall {
                    id: "call_read_01".into(),
                    call_type: "function".into(),
                    function: FunctionCall {
                        name: "read".into(),
                        arguments: args.into(),
                    },
                }]),
            ),
            parent_tool_use_id: None,
        },
        r#"{"v":1,"type":"assistant","message":{"role":"assistant","content":"Đọc file:","tool_calls":[{"id":"call_read_01","type":"function","function":{"name":"read","arguments":"{\"path\":\"tauri.conf.json\"}"}}]}}"#,
        DesktopEvent::AssistantMessage {
            text: Some("Đọc file:".into()),
            tool_calls: vec![ToolCallInfo {
                id: "call_read_01".into(),
                name: "read".into(),
                arguments: args.into(),
            }],
            parent_tool_use_id: None,
        },
    );
}

#[test]
fn parity_tool_result_ok_and_error() {
    assert_parity(
        "tool result ok",
        AgentEvent::ToolResult {
            tool_use_id: "toolu_01".into(),
            content: r#"{"productName": "zen-desktop"}"#.into(),
            is_error: false,
            parent_tool_use_id: None,
            parallel: false,
        },
        r#"{"v":1,"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_01","content":"{\"productName\": \"zen-desktop\"}"}]}}"#,
        DesktopEvent::ToolResult {
            tool_use_id: "toolu_01".into(),
            content: r#"{"productName": "zen-desktop"}"#.into(),
            is_error: false,
            parent_tool_use_id: None,
        },
    );
    assert_parity(
        "tool result error",
        AgentEvent::ToolResult {
            tool_use_id: "toolu_02".into(),
            content: "Error: file not found".into(),
            is_error: true,
            parent_tool_use_id: None,
            parallel: false,
        },
        r#"{"v":1,"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_02","content":"Error: file not found","is_error":true}]}}"#,
        DesktopEvent::ToolResult {
            tool_use_id: "toolu_02".into(),
            content: "Error: file not found".into(),
            is_error: true,
            parent_tool_use_id: None,
        },
    );
}

#[test]
fn parity_system_events() {
    assert_parity(
        "api retry",
        AgentEvent::ApiRetry {
            attempt: 2,
            max_retries: 5,
            retry_delay_ms: 1500,
            error_status: Some(429),
            error: "rate limit".into(),
        },
        r#"{"v":1,"type":"system","subtype":"api_retry","attempt":2,"max_retries":5,"retry_delay_ms":1500,"error_status":429,"error":"rate limit"}"#,
        DesktopEvent::ApiRetry {
            attempt: 2,
            max_retries: 5,
            retry_delay_ms: 1500,
            error_status: Some(429),
            error: "rate limit".into(),
        },
    );
    assert_parity(
        "compact boundary",
        AgentEvent::CompactBoundary {
            trigger: "auto".into(),
            pre_tokens: 10,
            summary: "summary".into(),
        },
        r#"{"v":1,"type":"system","subtype":"compact_boundary","trigger":"auto","pre_tokens":10}"#,
        DesktopEvent::CompactBoundary {
            trigger: "auto".into(),
            pre_tokens: 10,
        },
    );
    assert_parity(
        "permission denied",
        AgentEvent::PermissionDenied(PermissionDenial {
            tool_name: "Write".into(),
            tool_use_id: "call_write_1".into(),
            tool_input: Value::Null,
        }),
        r#"{"v":1,"type":"system","subtype":"permission_denied","tool_name":"Write","tool_use_id":"call_write_1"}"#,
        DesktopEvent::PermissionDenied {
            tool_name: "Write".into(),
            tool_use_id: "call_write_1".into(),
        },
    );
    assert_parity(
        "tool progress",
        AgentEvent::ToolProgress {
            tool_use_id: "t9".into(),
            tool_name: "Bash".into(),
            elapsed_ms: 4200,
        },
        r#"{"v":1,"type":"system","subtype":"tool_progress","tool_name":"Bash","tool_use_id":"t9","elapsed_ms":4200}"#,
        DesktopEvent::SystemMessage {
            event: "cli_system:tool_progress".into(),
            text: "tool Bash (t9) still running, 4200ms elapsed".into(),
        },
    );
    assert_parity(
        "prune",
        AgentEvent::Pruned {
            pruned: 3,
            tokens_saved: 512,
        },
        r#"{"v":1,"type":"system","subtype":"prune","pruned":3,"tokens_saved":512}"#,
        DesktopEvent::SystemMessage {
            event: "cli_system:prune".into(),
            text: "pruned 3 tool results, 512 tokens saved".into(),
        },
    );
}

#[test]
fn parity_text_delta_and_unknown_never_dropped() {
    assert_parity(
        "text delta",
        AgentEvent::TextDelta {
            text: "partial".into(),
        },
        r#"{"v":1,"type":"stream_event","event":{"delta":{"text":"partial"}}}"#,
        DesktopEvent::TextDelta {
            text: "partial".into(),
        },
    );
    // Events with no IPC v1 variant surface as Unknown on both paths,
    // never dropped silently. The variant strings differ by design
    // (each path names its own source), the contract is "Unknown".
    let embedded = translate_event(&AgentEvent::PermissionResolved {
        tool_use_id: "t1".into(),
        outcome: GateOutcome::DeniedNoPrompter,
    });
    assert!(
        matches!(embedded, Some(DesktopEvent::Unknown { .. })),
        "embedded gate event must surface as Unknown, got {embedded:?}"
    );
    let subprocess = subprocess_event(r#"{"v":1,"type":"mystery_type","payload":1}"#);
    assert!(
        matches!(subprocess, DesktopEvent::Unknown { .. }),
        "subprocess unknown type must surface as Unknown, got {subprocess:?}"
    );
}

#[test]
fn parity_result_success_rule() {
    // Subprocess: a result line projects to SessionEnd with
    // success = !is_error && subtype == "success" (DV-4 tier 2).
    let ok = subprocess_event(
        r#"{"v":1,"type":"result","subtype":"success","is_error":false,"result":"Xong.","session_id":"ses_m01","total_cost_usd":0.0,"duration_ms":9000,"num_turns":1,"usage":{"input_tokens":800,"output_tokens":120},"model":"cohere/north-mini-code:free"}"#,
    );
    match ok {
        DesktopEvent::SessionEnd {
            success,
            result,
            num_turns,
            input_tokens,
            output_tokens,
            model,
            ..
        } => {
            assert!(success);
            assert_eq!(result, "Xong.");
            assert_eq!(num_turns, 1);
            assert_eq!(input_tokens, 800);
            assert_eq!(output_tokens, 120);
            assert_eq!(model, "cohere/north-mini-code:free");
        }
        other => panic!("result must project to SessionEnd, got {other:?}"),
    }
    let err = subprocess_event(
        r#"{"v":1,"type":"result","subtype":"error_max_turns","is_error":true,"result":"too many turns","session_id":"ses_e","total_cost_usd":0.0,"duration_ms":100,"num_turns":5,"usage":{"input_tokens":1,"output_tokens":1}}"#,
    );
    assert!(
        matches!(err, DesktopEvent::SessionEnd { success: false, .. }),
        "error result must project to SessionEnd success=false, got {err:?}"
    );
    // The embedded side applies the same rule in run_attempt; the
    // scenario tests below assert SessionEnd.success == outcome.success
    // on real embedded runs.
}

// ---------------------------------------------------------------------------
// Scenario layer: whole embedded runs with a scripted backend
// ---------------------------------------------------------------------------

/// Scripted backend: the next queued reply (or error) per call; records
/// the model of every request.
struct Scripted {
    replies: Mutex<VecDeque<anyhow::Result<ChatResponse>>>,
    models: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl LlmBackend for Scripted {
    async fn chat(&self, req: ChatRequest) -> anyhow::Result<ChatResponse> {
        self.models.lock().unwrap().push(req.model.clone());
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(anyhow::anyhow!("scripted: no replies left")))
    }
}

fn text_reply(t: &str) -> anyhow::Result<ChatResponse> {
    Ok(ChatResponse {
        message: ChatMessage::assistant(Some(t.to_string()), None),
        usage: Usage::default(),
        finish_reason: Some("stop".to_string()),
    })
}

fn tool_reply(id: &str, name: &str) -> anyhow::Result<ChatResponse> {
    Ok(ChatResponse {
        message: ChatMessage::assistant(
            None,
            Some(vec![ToolCall {
                id: id.to_string(),
                call_type: "function".to_string(),
                function: FunctionCall {
                    name: name.to_string(),
                    arguments: "{}".to_string(),
                },
            }]),
        ),
        usage: Usage::default(),
        finish_reason: Some("tool_calls".to_string()),
    })
}

/// Read-only echo tool (allowed by the embedded permission policy).
struct Echo;

#[async_trait]
impl Tool for Echo {
    fn name(&self) -> &str {
        "Echo"
    }
    fn description(&self) -> &str {
        "echo"
    }
    fn parameters_schema(&self) -> Value {
        serde_json::json!({"type":"object","properties":{}})
    }
    fn is_read_only(&self) -> bool {
        true
    }
    async fn call(&self, _args: Value, _ctx: &ToolContext) -> ToolOutput {
        ToolOutput::ok("echoed")
    }
}

/// Mutating tool: denied unless the caller set dangerous_allow_all.
struct WriteFake;

#[async_trait]
impl Tool for WriteFake {
    fn name(&self) -> &str {
        "WriteFake"
    }
    fn description(&self) -> &str {
        "pretend to write"
    }
    fn parameters_schema(&self) -> Value {
        serde_json::json!({"type":"object","properties":{}})
    }
    fn is_read_only(&self) -> bool {
        false
    }
    async fn call(&self, _args: Value, _ctx: &ToolContext) -> ToolOutput {
        ToolOutput::ok("written")
    }
}

fn echo_registry() -> ToolRegistry {
    let mut r = ToolRegistry::new();
    r.register(Arc::new(Echo));
    r
}

fn write_registry() -> ToolRegistry {
    let mut r = ToolRegistry::new();
    r.register(Arc::new(WriteFake));
    r
}

/// One scripted queue per model attempt, in attempt order.
fn factory_for(
    queues: Vec<Vec<anyhow::Result<ChatResponse>>>,
    models: Arc<Mutex<Vec<String>>>,
) -> impl Fn(&str, Arc<dyn EventSink>) -> Arc<dyn LlmBackend> {
    let queues = Mutex::new(VecDeque::from(queues));
    move |_m, _s| {
        let q = queues.lock().unwrap().pop_front().unwrap_or_default();
        Arc::new(Scripted {
            replies: Mutex::new(q.into()),
            models: models.clone(),
        })
    }
}

fn opts() -> RunOptions {
    let mut o = RunOptions::new(
        "http://127.0.0.1:9/v1",
        "primary:free",
        std::env::temp_dir(),
    );
    o.max_turns = 5;
    o
}

/// Event kinds of a recording, in order, ignoring the telemetry-ready
/// system message preflight emits on both paths.
fn kinds(rec: &RecordingSink) -> Vec<&'static str> {
    rec.events()
        .iter()
        .filter(|e| {
            !matches!(
                &e.event,
                DesktopEvent::SystemMessage { event, .. } if event.starts_with("telemetry")
            )
        })
        .map(|e| match &e.event {
            DesktopEvent::AssistantMessage { .. } => "assistant",
            DesktopEvent::ToolResult { .. } => "tool_result",
            DesktopEvent::TextDelta { .. } => "text_delta",
            DesktopEvent::ApiRetry { .. } => "api_retry",
            DesktopEvent::CompactBoundary { .. } => "compact",
            DesktopEvent::PermissionDenied { .. } => "permission_denied",
            DesktopEvent::SystemMessage { .. } => "system",
            DesktopEvent::Unknown { .. } => "unknown",
            DesktopEvent::SessionEnd { .. } => "session_end",
        })
        .collect()
}

fn session_ends(rec: &RecordingSink) -> Vec<DesktopEvent> {
    rec.events()
        .into_iter()
        .map(|e| e.event)
        .filter(|e| matches!(e, DesktopEvent::SessionEnd { .. }))
        .collect()
}

#[tokio::test]
async fn scenario_text_run_event_order() {
    let models = Arc::new(Mutex::new(vec![]));
    let f = factory_for(vec![vec![text_reply("hello")]], models);
    let rec = Arc::new(RecordingSink::new());
    let sink: Arc<dyn DesktopEventSink> = rec.clone();
    let handle = CliRunHandle::new();
    let out = run_embedded_task_with(&opts(), "hi", sink, &handle, &f, echo_registry)
        .await
        .unwrap();
    assert!(out.success, "{out:?}");
    assert_eq!(kinds(&rec), ["assistant", "session_end"]);
    let ends = session_ends(&rec);
    assert_eq!(ends.len(), 1, "SessionEnd exactly once");
    match &ends[0] {
        DesktopEvent::SessionEnd {
            success,
            result,
            num_turns,
            model,
            ..
        } => {
            assert_eq!(*success, out.success);
            assert_eq!(result, &out.result);
            assert_eq!(*num_turns, 1);
            assert_eq!(model, "primary:free");
        }
        other => panic!("expected SessionEnd, got {other:?}"),
    }
    // Envelope sequence numbers strictly increase.
    let seqs: Vec<u64> = rec.events().iter().map(|e| e.seq).collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "seq order: {seqs:?}");
}

#[tokio::test]
async fn scenario_tool_round_trip_event_order() {
    let models = Arc::new(Mutex::new(vec![]));
    let f = factory_for(
        vec![vec![tool_reply("t1", "Echo"), text_reply("done")]],
        models,
    );
    let rec = Arc::new(RecordingSink::new());
    let sink: Arc<dyn DesktopEventSink> = rec.clone();
    let handle = CliRunHandle::new();
    let out = run_embedded_task_with(&opts(), "go", sink, &handle, &f, echo_registry)
        .await
        .unwrap();
    assert!(out.success, "{out:?}");
    assert_eq!(out.num_turns, 2);
    // The agent classifies every tool call at the permission gate;
    // IPC v1 has no variant for that, so it surfaces as
    // Unknown{permission_classified} between the call and its result
    // (plan section 7: keep Unknown, no IPC change).
    assert_eq!(
        kinds(&rec),
        [
            "assistant",
            "unknown",
            "tool_result",
            "assistant",
            "session_end"
        ]
    );
    let classified = rec.events().iter().any(|e| {
        matches!(
            &e.event,
            DesktopEvent::Unknown { variant } if variant == "permission_classified"
        )
    });
    assert!(classified, "gate classification must surface as Unknown");
    // The tool result answers the call the assistant made.
    let events = rec.events();
    let call_id = events.iter().find_map(|e| match &e.event {
        DesktopEvent::AssistantMessage { tool_calls, .. } if !tool_calls.is_empty() => {
            Some(tool_calls[0].id.clone())
        }
        _ => None,
    });
    assert_eq!(call_id.as_deref(), Some("t1"));
}

#[tokio::test]
async fn scenario_provider_fallback_event_and_single_session_end() {
    let models = Arc::new(Mutex::new(vec![]));
    let f = factory_for(
        vec![
            vec![Err(anyhow::anyhow!("429 rate limit"))],
            vec![text_reply("ok from fallback")],
        ],
        models,
    );
    let mut o = opts();
    o.fallback_models = vec!["fb1:free".to_string()];
    let rec = Arc::new(RecordingSink::new());
    let sink: Arc<dyn DesktopEventSink> = rec.clone();
    let handle = CliRunHandle::new();
    let out = run_embedded_task_with(&o, "hi", sink, &handle, &f, echo_registry)
        .await
        .unwrap();
    assert!(out.success, "{out:?}");
    assert_eq!(out.model, "fb1:free");
    assert_eq!(session_ends(&rec).len(), 1, "SessionEnd exactly once");
    let retry = rec.events().iter().any(|e| {
        matches!(
            &e.event,
            DesktopEvent::SystemMessage { event, .. } if event == "cli_fallback_retry"
        )
    });
    assert!(retry, "fallback retry system message expected");
}

#[tokio::test]
async fn scenario_permission_denied_surfaces_and_run_continues() {
    let models = Arc::new(Mutex::new(vec![]));
    let f = factory_for(
        vec![vec![
            tool_reply("w1", "WriteFake"),
            text_reply("understood"),
        ]],
        models,
    );
    let rec = Arc::new(RecordingSink::new());
    let sink: Arc<dyn DesktopEventSink> = rec.clone();
    let handle = CliRunHandle::new();
    let out = run_embedded_task_with(&opts(), "write it", sink, &handle, &f, write_registry)
        .await
        .unwrap();
    assert!(out.success, "denial is fed back, run continues: {out:?}");
    let denied = rec.events().iter().any(|e| {
        matches!(
            &e.event,
            DesktopEvent::PermissionDenied { tool_name, tool_use_id }
                if tool_name == "WriteFake" && tool_use_id == "w1"
        )
    });
    assert!(
        denied,
        "PermissionDenied event expected: {:?}",
        rec.events()
    );
    let error_result = rec.events().iter().any(|e| {
        matches!(
            &e.event,
            DesktopEvent::ToolResult { tool_use_id, is_error: true, .. } if tool_use_id == "w1"
        )
    });
    assert!(error_result, "denied call must still produce a tool result");
}

#[tokio::test]
async fn scenario_budget_stop_maps_to_interrupted() {
    let models = Arc::new(Mutex::new(vec![]));
    let f = factory_for(
        vec![vec![
            tool_reply("t1", "Echo"),
            tool_reply("t2", "Echo"),
            text_reply("never"),
        ]],
        models,
    );
    let mut o = opts();
    o.max_turns = 10;
    o.budget = Some(zen_engine::budget::TaskBudget {
        max_input_tokens: u64::MAX,
        max_output_tokens: u64::MAX,
        max_tool_calls: 1,
        max_duration_secs: u64::MAX,
    });
    let rec = Arc::new(RecordingSink::new());
    let sink: Arc<dyn DesktopEventSink> = rec.clone();
    let handle = CliRunHandle::new();
    let out = run_embedded_task_with(&o, "go", sink, &handle, &f, echo_registry)
        .await
        .unwrap();
    assert!(!out.success, "{out:?}");
    assert_eq!(out.exit, CliExit::Interrupted);
    assert_eq!(out.exit_code, 130);
    assert!(
        out.stop_reason
            .as_deref()
            .unwrap_or("")
            .starts_with("budget:"),
        "{out:?}"
    );
    let ends = session_ends(&rec);
    assert_eq!(ends.len(), 1);
    assert!(
        matches!(&ends[0], DesktopEvent::SessionEnd { success: false, .. }),
        "SessionEnd must report the stopped run as failed"
    );
}

#[tokio::test]
async fn scenario_max_turns_maps_to_error() {
    let models = Arc::new(Mutex::new(vec![]));
    let f = factory_for(
        vec![vec![
            tool_reply("t1", "Echo"),
            tool_reply("t2", "Echo"),
            tool_reply("t3", "Echo"),
            tool_reply("t4", "Echo"),
        ]],
        models,
    );
    let mut o = opts();
    o.max_turns = 2;
    let rec = Arc::new(RecordingSink::new());
    let sink: Arc<dyn DesktopEventSink> = rec.clone();
    let handle = CliRunHandle::new();
    let out = run_embedded_task_with(&o, "go", sink, &handle, &f, echo_registry)
        .await
        .unwrap();
    assert!(!out.success, "{out:?}");
    assert_eq!(out.exit, CliExit::Error);
    assert_eq!(out.exit_code, 1);
    assert_eq!(session_ends(&rec).len(), 1);
}

#[tokio::test]
async fn scenario_preflight_failure_emits_nothing() {
    let models = Arc::new(Mutex::new(vec![]));
    let f = factory_for(vec![vec![text_reply("never")]], models);
    let rec = Arc::new(RecordingSink::new());
    let sink: Arc<dyn DesktopEventSink> = rec.clone();
    let handle = CliRunHandle::new();
    let err = run_embedded_task_with(&opts(), "   ", sink, &handle, &f, echo_registry)
        .await
        .expect_err("empty prompt must fail preflight");
    assert!(err.to_string().contains("empty task"), "{err}");
    assert!(rec.events().is_empty(), "no events before preflight passes");
    assert!(session_ends(&rec).is_empty());
}

#[test]
fn harness_inventory_report() {
    let rows = [
        ("P1", "parity assistant text"),
        ("P2", "parity assistant tool call"),
        ("P3", "parity tool result ok/error"),
        (
            "P4",
            "parity system events (retry, compact, denied, progress, prune)",
        ),
        ("P5", "parity text delta + unknown never dropped"),
        ("P6", "parity result success rule"),
        ("S1", "scenario text run event order"),
        ("S2", "scenario tool round-trip event order"),
        ("S3", "scenario provider fallback + single SessionEnd"),
        ("S4", "scenario permission denied surfaces, run continues"),
        ("S5", "scenario budget stop -> Interrupted 130"),
        ("S6", "scenario max turns -> Error 1"),
        ("S7", "scenario preflight failure emits nothing"),
    ];
    println!("embed_harness inventory ({} checks):", rows.len());
    for (id, name) in rows {
        println!("  {id}  {name}");
    }
}
