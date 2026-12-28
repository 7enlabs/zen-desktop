//! Minimal MCP (Model Context Protocol) server over stdio for Zen Desktop.
//!
//! Transport: newline-delimited JSON-RPC 2.0 on stdin/stdout, one request per
//! line, one response per line. No framework, std only + serde.
//!
//! Every tool call goes through `approval_gate::gate_tool_call` first:
//!   never-tier   -> DENIED
//!   not in policy-> DENIED (default-deny; policy comes from
//!                   ZEN_MCP_ALLOW="a,b,c" or <config>/mcp-policy.json)
//!   ask-first    -> APPROVAL_REQUIRED unless an unexpired, single-use grant
//!                   exists for this session + tool + idempotency key
//!   auto         -> allowed once policy names it
//! Only after the gate allows a call does the tool actually run. Read-only
//! tools are auto-tier; `zen_run_task` (spawns `zen -p`) is ask-first.
//!
//! Sessions: read tools default to session "*" (any); `zen_run_task` runs in
//! args.session_id or "mcp-default". An approval granted for session A never
//! authorizes session B (gate semantics, same as Sen).

use std::io::{BufRead, Write};
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::approval_gate::{
    gate_tool_call, ActivityLog, ApprovalStore, ApprovalTier, GateDecision, ToolPolicy,
};
use crate::events::DesktopEventSink;
use crate::session_store::SessionStore;
use crate::timeline;

const DEFAULT_SESSION: &str = "mcp-default";
const PROTOCOL_VERSION: &str = "2025-06-18";

pub struct McpState {
    pub policy: ToolPolicy,
    pub approvals: ApprovalStore,
    pub log: ActivityLog,
    pub policy_file: Option<PathBuf>,
}

impl McpState {
    /// Build state from `ZEN_MCP_ALLOW` (comma separated) and/or
    /// `<config>/mcp-policy.json` (`{"allow": ["..."]}`). Missing both ->
    /// empty policy -> default-deny everything.
    pub fn from_env() -> McpState {
        let mut policy = ToolPolicy::new();
        if let Ok(raw) = std::env::var("ZEN_MCP_ALLOW") {
            for name in raw.split(',') {
                let n = name.trim();
                if !n.is_empty() {
                    policy.allow_tool(n);
                }
            }
        }
        let policy_file = config_dir().map(|d| d.join("mcp-policy.json"));
        if let Some(path) = &policy_file {
            let mut allow = Vec::new();
            if let Ok(text) = std::fs::read_to_string(path) {
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    if let Some(arr) = v.get("allow").and_then(|a| a.as_array()) {
                        for item in arr {
                            if let Some(s) = item.as_str() {
                                allow.push(s.to_string());
                            }
                        }
                    }
                }
            }
            for name in allow {
                policy.allow_tool(&name);
            }
        }
        let mut state = McpState {
            policy,
            approvals: ApprovalStore::new(),
            log: ActivityLog::new(),
            policy_file,
        };
        state.load_grants();
        state
    }

    /// Write the live grants back to `<config>/approvals.json` after an
    /// ask-first grant is spent, so a single-use approval cannot come back.
    pub fn persist_grants(&mut self) {
        let Some(dir) = config_dir() else { return };
        let path = dir.join("approvals.json");
        let grants = self.approvals.list();
        if let Ok(text) = serde_json::to_string_pretty(&grants) {
            let _ = std::fs::write(path, text);
        }
    }

    /// Seed approvals from `<config>/approvals.json` (written by the desktop
    /// UI command `zen_gate_approve`). Expired grants are dropped by find().
    pub fn load_grants(&mut self) {
        self.approvals = ApprovalStore::new();
        let Some(dir) = config_dir() else { return };
        let Ok(text) = std::fs::read_to_string(dir.join("approvals.json")) else {
            return;
        };
        let Ok(list) = serde_json::from_str::<Vec<crate::approval_gate::Approval>>(&text) else {
            return;
        };
        for a in list {
            if a.expires_at_secs > crate::approval_gate::epoch_seconds_now_u64() {
                self.approvals.grant_with_expiry(
                    &a.tool_name,
                    &a.idempotency_key,
                    &a.granted_by,
                    &a.session_id,
                    a.expires_at_secs,
                );
            }
        }
    }
}

fn config_dir() -> Option<PathBuf> {
    if let Ok(d) = std::env::var("ZEN_CONFIG_DIR") {
        if !d.trim().is_empty() {
            return Some(PathBuf::from(d));
        }
    }
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .ok()
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| PathBuf::from(h).join(".config"))
        })?;
    Some(base.join("zen-desktop"))
}

fn tool_defs() -> Vec<Value> {
    vec![
        json!({
            "name": "zen_list_sessions",
            "description": "List saved Zen Desktop sessions (id, title, model, cwd, message count).",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        }),
        json!({
            "name": "zen_get_timeline",
            "description": "Read the timeline (reasoning, tool calls, messages) of one saved session.",
            "inputSchema": {
                "type": "object",
                "properties": {"session_id": {"type": "string"}},
                "required": ["session_id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "zen_get_log_since",
            "description": "Read raw desktop event envelopes of a saved session starting at index `since`.",
            "inputSchema": {
                "type": "object",
                "properties": {"session_id": {"type": "string"}, "since": {"type": "integer"}},
                "required": ["session_id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "zen_run_task",
            "description": "Run a Zen Desktop task (spawns the zen CLI). Requires an approval for tool=zen_run_task with the same session_id and idempotency_key.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prompt": {"type": "string"},
                    "session_id": {"type": "string"},
                    "idempotency_key": {"type": "string"},
                    "cwd": {"type": "string"},
                    "model": {"type": "string"},
                    "base_url": {"type": "string"}
                },
                "required": ["prompt", "idempotency_key"],
                "additionalProperties": false
            }
        }),
    ]
}

/// Handle one parsed JSON-RPC message. Returns the response line, or None
/// for notifications (no `id`).
pub fn handle_message(state: &mut McpState, msg: &Value) -> Option<Value> {
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let id = msg.get("id").cloned();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);

    // Notifications (no id) never get a response.
    let rid = id?;
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or(PROTOCOL_VERSION),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "zen-desktop", "version": env!("CARGO_PKG_VERSION")}
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tool_defs()})),
        "tools/call" => call_tool(state, &params),
        other => Err((-32601, format!("method not found: {other}"))),
    };
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": rid, "result": r}),
        Err((code, message)) => {
            json!({"jsonrpc": "2.0", "id": rid, "error": {"code": code, "message": message}})
        }
    })
}

fn call_tool(state: &mut McpState, params: &Value) -> Result<Value, (i64, String)> {
    let name = params
        .get("name")
        .and_then(|n| n.as_str())
        .ok_or((-32602, "missing tool name".to_string()))?;
    let args = params.get("arguments").cloned().unwrap_or(json!({}));
    let idem = args
        .get("idempotency_key")
        .and_then(|k| k.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("mcp-{}", std::process::id()));
    let session = args
        .get("session_id")
        .and_then(|s| s.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(DEFAULT_SESSION)
        .to_string();
    let actor = "mcp";

    let ev = gate_tool_call(
        &state.policy,
        &mut state.approvals,
        &mut state.log,
        actor,
        name,
        &idem,
        &session,
    );
    let tier = ev.tier.as_str();
    match ev.decision {
        GateDecision::Deny => Ok(tool_error(name, tier, &ev.reason)),
        GateDecision::AskFirst => Ok(json!({
            "content": [{"type": "text", "text": format!("APPROVAL_REQUIRED: {}", ev.reason)}],
            "isError": true
        })),
        GateDecision::Allow => {
            if ev.tier == ApprovalTier::AskFirst {
                state.persist_grants();
            }
            match run_tool(name, &args) {
                Ok(text) => Ok(json!({
                    "content": [{"type": "text", "text": text}],
                    "isError": false
                })),
                Err(e) => Ok(tool_error(name, tier, &e)),
            }
        }
    }
}

fn tool_error(name: &str, tier: &str, reason: &str) -> Value {
    json!({
        "content": [{"type": "text", "text": format!("{name} (tier {tier}): {reason}")}],
        "isError": true
    })
}

struct NullSink;
impl DesktopEventSink for NullSink {
    fn emit_desktop(&self, _ev: crate::events::DesktopEvent) {}
}

fn run_tool(name: &str, args: &Value) -> Result<String, String> {
    match name {
        "zen_list_sessions" => {
            let store = SessionStore::with_default_root().map_err(|e| e.to_string())?;
            let sessions = store.list_sessions().map_err(|e| e.to_string())?;
            serde_json::to_string(&sessions).map_err(|e| e.to_string())
        }
        "zen_get_timeline" => {
            let sid = str_arg(args, "session_id")?;
            validate_session_id(&sid)?;
            let store = SessionStore::with_default_root().map_err(|e| e.to_string())?;
            let raw = std::fs::read_to_string(store.root().join(format!("{sid}.ndjson")))
                .map_err(|e| e.to_string())?;
            let envs = crate::events::parse_ndjson(&raw).map_err(|e| e.to_string())?;
            let entries = timeline::build_timeline(&envs);
            serde_json::to_string(&entries).map_err(|e| e.to_string())
        }
        "zen_get_log_since" => {
            let sid = str_arg(args, "session_id")?;
            validate_session_id(&sid)?;
            let since = args.get("since").and_then(|s| s.as_u64()).unwrap_or(0) as usize;
            let store = SessionStore::with_default_root().map_err(|e| e.to_string())?;
            let raw = std::fs::read_to_string(store.root().join(format!("{sid}.ndjson")))
                .map_err(|e| e.to_string())?;
            let envs = crate::events::parse_ndjson(&raw).map_err(|e| e.to_string())?;
            let slice: Vec<_> = envs.into_iter().skip(since).collect();
            serde_json::to_string(&slice).map_err(|e| e.to_string())
        }
        "zen_run_task" => {
            let prompt = str_arg(args, "prompt")?;
            let cwd = args
                .get("cwd")
                .and_then(|c| c.as_str())
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            let model = args
                .get("model")
                .and_then(|m| m.as_str())
                .unwrap_or("deepseek-v4.1-flash")
                .to_string();
            if !crate::cost_firewall::is_free_model(&model) {
                return Err(format!("only free models are allowed (got {model:?})"));
            }
            let base_url = args
                .get("base_url")
                .and_then(|b| b.as_str())
                .unwrap_or("")
                .to_string();
            if base_url.trim().is_empty() {
                return Err("no base_url: pass a free OpenAI-compatible endpoint".to_string());
            }
            let opts = crate::RunOptions::new(base_url, model, cwd);
            let handle = crate::CliRunHandle::new();
            let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
            let outcome = rt
                .block_on(crate::run_task(
                    &opts,
                    &prompt,
                    std::sync::Arc::new(NullSink),
                    &handle,
                ))
                .map_err(|e| e.to_string())?;
            Ok(json!({
                "exit_code": outcome.exit_code,
                "success": outcome.success,
                "result": outcome.result,
                "num_turns": outcome.num_turns,
                "model": outcome.model,
                "duration_ms": outcome.duration_ms,
                "stop_reason": outcome.stop_reason,
                "timed_out": outcome.timed_out
            })
            .to_string())
        }
        other => Err(format!("unknown tool: {other}")),
    }
}

fn str_arg(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| format!("missing string argument: {key}"))
}

fn validate_session_id(sid: &str) -> Result<(), String> {
    if sid.trim().is_empty() || sid.contains('/') || sid.contains('\\') || sid.contains("..") {
        return Err("invalid session id".to_string());
    }
    Ok(())
}

/// Read stdin line by line, answer each request, flush.
pub fn serve_stdio() -> std::io::Result<()> {
    let mut state = McpState::from_env();
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let err = json!({"jsonrpc": "2.0", "id": Value::Null, "error": {"code": -32700, "message": format!("parse error: {e}")}});
                writeln!(out, "{err}")?;
                out.flush()?;
                continue;
            }
        };
        if let Some(resp) = handle_message(&mut state, &msg) {
            writeln!(out, "{resp}")?;
            out.flush()?;
        }
    }
    Ok(())
}

/// True when argv asks for the stdio MCP server.
pub fn wants_mcp_server(args: &[String]) -> bool {
    args.iter().any(|a| a == "--mcp-server")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::approval_gate::{ActivityLog, ApprovalStore, ToolPolicy};

    fn state_with(allow: &[&str]) -> McpState {
        let mut policy = ToolPolicy::new();
        for t in allow {
            policy.allow_tool(t);
        }
        McpState {
            policy,
            approvals: ApprovalStore::new(),
            log: ActivityLog::new(),
            policy_file: None,
        }
    }

    #[test]
    fn initialize_reports_tools_capability() {
        let mut st = state_with(&[]);
        let msg = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
        let resp = handle_message(&mut st, &msg).unwrap();
        assert_eq!(resp["result"]["capabilities"]["tools"], json!({}));
        assert_eq!(resp["result"]["serverInfo"]["name"], "zen-desktop");
    }

    #[test]
    fn tools_list_has_four_tools() {
        let mut st = state_with(&[]);
        let resp = handle_message(
            &mut st,
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        )
        .unwrap();
        let names: Vec<_> = resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            names,
            vec![
                "zen_list_sessions",
                "zen_get_timeline",
                "zen_get_log_since",
                "zen_run_task"
            ]
        );
    }

    #[test]
    fn default_deny_blocks_even_auto_tool() {
        let mut st = state_with(&[]);
        let resp = handle_message(
            &mut st,
            &json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"zen_list_sessions","arguments":{}}}),
        ).unwrap();
        assert_eq!(resp["result"]["isError"], true);
        assert!(resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("default-deny"));
    }

    #[test]
    fn policy_allows_auto_tool_and_it_runs() {
        let mut st = state_with(&["zen_list_sessions"]);
        let resp = handle_message(
            &mut st,
            &json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"zen_list_sessions","arguments":{}}}),
        ).unwrap();
        // Either the session store is readable (isError false) or an IO error
        // string, but never a gate refusal.
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!text.contains("default-deny"), "{text}");
        assert!(!text.contains("APPROVAL_REQUIRED"), "{text}");
    }

    #[test]
    fn ask_first_requires_approval_then_runs_or_errors() {
        let mut st = state_with(&["zen_run_task"]);
        let call = json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"zen_run_task","arguments":{"prompt":"hi","idempotency_key":"k1","session_id":"s1"}}});
        let first = handle_message(&mut st, &call).unwrap();
        assert!(first["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("APPROVAL_REQUIRED"));
        st.approvals.grant("zen_run_task", "k1", "test-user", "s1");
        let second = handle_message(&mut st, &call).unwrap();
        let text = second["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!text.starts_with("APPROVAL_REQUIRED"), "{text}");
        // single use: the grant is spent
        let third = handle_message(&mut st, &call).unwrap();
        assert!(third["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("APPROVAL_REQUIRED"));
    }

    #[test]
    fn unknown_method_is_jsonrpc_error() {
        let mut st = state_with(&[]);
        let resp =
            handle_message(&mut st, &json!({"jsonrpc":"2.0","id":6,"method":"nope"})).unwrap();
        assert_eq!(resp["error"]["code"], -32601);
    }
}
